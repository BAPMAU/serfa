# Préparer et publier la première version stable

Le premier tag proposé est `v0.1.0`. La release distribue une archive source et sa somme SHA-256. Homebrew compile avec le `Cargo.lock` de l’archive. Le tap reste le dépôt serfa, avec le canal `--HEAD` sur `main`.

## Produire l’archive candidate

Depuis la racine du dépôt, choisir le commit de release. Le bloc ci-dessous prend le `HEAD` courant. Pour publier, partir du commit retenu sur `main` : le bloc s’arrête sur un commit absent de `origin/main`. Relire ensuite les [notes de version](releases/v0.1.0.md) à ce commit. Lancer les blocs de ce document dans un shell dédié (`sh`) : `set -eu` le ferme au premier échec, sans fermer le terminal.

```sh
set -eu
tag=v0.1.0
version=${tag#v}
commit=$(git rev-parse --verify 'HEAD^{commit}')
git fetch --quiet origin main
git merge-base --is-ancestor "$commit" origin/main
stage=$(mktemp -d)
asset="serfa-$version.tar.gz"

git -c tar.umask=0022 -c 'tar.tar.gz.command=gzip -n -6' \
  archive --format=tar.gz --prefix="serfa-$version/" "$commit" > "$stage/$asset"
(cd "$stage" && shasum -a 256 "$asset" > "$asset.sha256")
sha256=$(cut -d ' ' -f 1 "$stage/$asset.sha256")
tar -xzf "$stage/$asset" -C "$stage"
test -f "$stage/serfa-$version/LICENSE"
grep -qx "version = \"$version\"" "$stage/serfa-$version/Cargo.toml"
```

`git archive` prend les fichiers suivis au commit, dont le workspace Rust, son verrou, le skill complet, ses modèles et les contrats. À versions de Git et gzip identiques, le préfixe fixe, les modes normalisés et `gzip -n` permettent de régénérer les mêmes octets. Conserver l’archive vérifiée et publier ce fichier tel quel. Si le répertoire temporaire a disparu d’ici la publication, régénérer l’archive au même commit et vérifier que sa somme n’a pas changé.

## Répéter l’installation avant publication

Sur un Mac de test sans tap ni installation serfa, préparer un tap local dans le répertoire temporaire. La formule de ce tap lira l’archive candidate en `file://` et clonera le même commit pour le test HEAD. Exécuter les blocs dans le même shell que l’étape précédente.

```sh
git init --bare --initial-branch=main "$stage/source.git"
git -C "$stage/source.git" fetch --no-tags "$(pwd -P)" "$commit:refs/heads/main"
mkdir -p "$stage/tap/Formula"
git init --initial-branch=main "$stage/tap"
git show "$commit:Formula/serfa.rb" > "$stage/tap/Formula/serfa.rb"
printf '  url "file://%s/%s"\n  sha256 "%s"\n' "$stage" "$asset" "$sha256"
printf '  head "file://%s/source.git", branch: "main", using: :git\n' "$stage"
```

Dans `$stage/tap/Formula/serfa.rb`, insérer les lignes `url` et `sha256` affichées après `homepage`, remplacer la ligne `head` par la troisième, puis installer le tap local. Si Homebrew requiert une approbation de confiance, vérifier la formule puis exécuter `brew trust --tap bapmau/serfa` après le `brew tap`. Ce tap de répétition contient uniquement la formule candidate. L’approbation du tap couvre les deux installations, même après la désinstallation du stable. Après le `brew untap`, la retirer avec `brew untrust --tap bapmau/serfa`, pour que l’étape 4 de la publication redemande l’approbation du tap public.

```sh
git -C "$stage/tap" add Formula/serfa.rb
git -C "$stage/tap" -c user.name=Serfa -c user.email=serfa@example.invalid \
  commit -m "Stage the local release candidate"
brew tap bapmau/serfa "$stage/tap"
brew install serfa
brew test serfa
test "$(serfa --version)" = "$version"
share="$(brew --prefix serfa)/share/serfa"
diff -r "$stage/serfa-$version/skills" "$share/skills"
for contract in "$stage/serfa-$version"/docs/contract-v*.md; do
  cmp "$contract" "$share/docs/${contract##*/}"
done
brew uninstall serfa
brew install --HEAD serfa
brew test --HEAD serfa
brew uninstall serfa
brew untap bapmau/serfa
```

## Publier et activer le canal stable

1. Vérifier que la CI de `main` est verte sur ce commit : la commande affiche `success`, et seulement ce mot.

   ```sh
   gh run list --commit "$commit" --workflow ci.yml --event push --json conclusion --jq '.[].conclusion' | sort -u
   ```

   Après validation de la publication par le mainteneur, créer le tag annoté sur le commit vérifié (`git tag -a "$tag" "$commit" -m "serfa $version"`), puis pousser ce tag (`git push origin "refs/tags/$tag"`).
2. Publier l’archive vérifiée et sa somme avec les notes du commit. Utiliser l’asset ajouté à la release, dont on maîtrise les octets.

   ```sh
   gh release create "$tag" "$stage/$asset" "$stage/$asset.sha256" \
     --verify-tag --title "serfa $version" \
     --notes-file "$stage/serfa-$version/docs/releases/$tag.md"
   ```

3. Une fois la release accessible publiquement, vérifier le téléchargement sans authentification. Reporter les lignes imprimées dans `Formula/serfa.rb` après `homepage` : `brew style` les veut avant `license`. Dans la même PR d’activation du stable, passer à `brew install serfa` et `brew reinstall serfa` les commandes `--HEAD` de la doc utilisateur (README, migration depuis le POC Go) et y renvoyer au parcours Cargo ci-dessous. Conserver les assets de la release associés au tag.

   ```sh
   url="https://github.com/bapmau/serfa/releases/download/$tag/$asset"
   curl --disable --fail --silent --show-error --location "$url" -o "$stage/download.tar.gz"
   cmp "$stage/$asset" "$stage/download.tar.gz"
   printf '  url "%s"\n  sha256 "%s"\n' "$url" "$sha256"
   ```

4. Depuis un macOS propre et un clone au tag, rejouer les deux premières sections avant l’intégration de la PR d’activation, en mettant dans la formule du tap local les lignes `url` et `sha256` imprimées à l’étape 3 au lieu de celles en `file://`. Ne pas reprendre la somme recalculée sur ce Mac : une autre version de Git ou de gzip peut produire d’autres octets, et `brew install` refuserait alors l’asset publié. Une fois la PR intégrée, vérifier le parcours public suivant sur un Mac propre, avec le port `7777` libre. Si Homebrew demande d’approuver la formule publique, exécuter `brew trust --formula bapmau/serfa/serfa` après le `brew tap`.

   ```sh
   set -eu
   tag=v0.1.0
   version=${tag#v}
   stage=$(mktemp -d)
   curl --disable --fail --silent --show-error --location \
     "https://github.com/bapmau/serfa/releases/download/$tag/serfa-$version.tar.gz" | tar -xzf - -C "$stage"
   brew tap bapmau/serfa https://github.com/bapmau/serfa
   brew install serfa
   brew test serfa
   test "$(serfa --version)" = "$version"
   share="$(brew --prefix serfa)/share/serfa"
   diff -r "$stage/serfa-$version/skills" "$share/skills"
   for contract in "$stage/serfa-$version"/docs/contract-v*.md; do
     cmp "$contract" "$share/docs/${contract##*/}"
   done
   brew services start serfa
   trap 'brew services stop serfa' EXIT
   for attempt in 1 2 3 4 5 6 7 8 9 10; do
     if serfa list --json >/dev/null 2>&1; then break; fi
     sleep 1
   done
   serfa list --json
   ```

## Installer depuis le tag avec Cargo

Avec Rust et Cargo installés, compiler depuis le clone au tag. Le skill, ses modèles et les contrats restent disponibles dans l’arborescence du clone.

```sh
git clone --branch v0.1.0 --depth 1 https://github.com/bapmau/serfa.git serfa-v0.1.0
cd serfa-v0.1.0
cargo install --locked --path server
serfa --version
```

`serfa` démarre alors le serveur. Pour le skill et le MCP, suivre le README avec `$PWD/skills/serfa` comme source du lien et `$HOME/.cargo/bin/serfa mcp-headers` comme `headersHelper`.
