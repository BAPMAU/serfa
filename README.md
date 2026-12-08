# serfa

Votre équipe doit choisir quand publier ses notes de version. Avec Serfa,
décrivez les choix dans un JSON Schema, ouvrez la page de la question dans le
navigateur et relisez le jour choisi depuis le terminal. Une question est
immuable : pour changer ses choix, créez-en une autre.

Le serveur et les liens sont locaux à la machine où tourne Serfa. Les liens de
question, de tableau de bord et de page autonome donnent accès à leur contenu :
gardez-les privés. Voir la [politique de sécurité](SECURITY.md).

## Installer

Sur macOS avec Homebrew, installez la version de développement. La formule
compile Serfa depuis `main` et installe aussi le skill agent. Le canal stable
reste à publier.

```sh
brew tap bapmau/serfa https://github.com/bapmau/serfa
brew install --HEAD serfa
```

Clonez le dépôt pour récupérer les fichiers d’exemple. Si vous l’avez déjà
cloné, placez-vous à sa racine.

```sh
git clone https://github.com/bapmau/serfa.git
cd serfa
```

Vous pouvez aussi compiler depuis ce clone avec Rust et Cargo.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
```

Depuis le prototype Go, voir la [note de migration](docs/migration-go.md).

## Mettre à jour

La formule n'a pas encore de version stable : `brew install --HEAD` compile `main`, et le tap est ce dépôt même. Une PR mergée n'atteint la machine qu'avec :

```sh
brew update                       # le tap, donc la formule, à jour de main
brew upgrade --fetch-HEAD serfa   # recompile main ; sans --fetch-HEAD, brew ne voit pas qu'une installation --HEAD a vieilli
brew services restart serfa       # brew upgrade ne redémarre pas le service, qui garde l'ancien binaire
```

`serfa --version` donne le commit installé (`HEAD-<commit>`). Le skill relié à `~/.claude/skills/serfa` passe par `opt/serfa`, que la mise à jour fait pointer vers le nouveau dossier : une session qui charge le skill ensuite lit la nouvelle version.

## Démarrage rapide

Depuis la racine du clone, comptez moins de trois minutes après installation.
Le parcours utilise le terminal, le navigateur et une base SQLite neuve.
Laissez ce terminal ouvert pour conserver les variables du parcours.

1. Lancez Serfa sur le port de l’exemple, dans un dossier temporaire privé.
   Attendez le message `listening on`.

   ```sh
   serfa_demo_dir="$(mktemp -d)"
   serfa_demo_addr=127.0.0.1:17777
   serfa serve --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" &
   serfa_demo_pid=$!
   ```

2. Créez la question avec le [schéma fourni](examples/quickstart/schema.json)
   et le [formulaire générique](skills/serfa/page.html) livré avec Serfa.

   ```sh
   serfa ask q1 --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" \
     --schema examples/quickstart/schema.json --page skills/serfa/page.html
   ```

3. Ouvrez le lien de la ligne `page:` dans votre navigateur. Sélectionnez
   **jeudi**, cliquez sur **Envoyer** et vérifiez le message **Réponse
   enregistrée.**

4. Relisez la réponse. La sortie affiche `{"jour": "jeudi"}` dans les réponses.
   Ouvrez ensuite le lien imprimé par `dashboard` pour voir la question et son
   état.

   ```sh
   serfa show q1 --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   serfa dashboard --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   ```

| Page de question | Tableau de bord |
| --- | --- |
| ![Formulaire et réponse enregistrée pour les notes de version](examples/quickstart/question.png) | ![Tableau de bord avec une question ayant reçu une réponse valide](examples/quickstart/dashboard.png) |

Par défaut, en lançant simplement `serfa serve`, Serfa écoute sur
`http://127.0.0.1:7777` et utilise `~/.serfa/serfa.db`.
Avec Homebrew, `brew services start serfa` lance le service avec ces valeurs.

## Brancher le MCP

Pour utiliser les outils depuis [Claude Code](https://code.claude.com/docs/en/mcp),
démarrez Serfa avec l’adresse et la base par défaut, puis enregistrez le serveur
MCP dans la configuration utilisateur.

```sh
claude mcp add-json -s user serfa "{\"type\":\"http\",\"url\":\"http://127.0.0.1:7777/mcp\",\"headersHelper\":\"$(brew --prefix)/opt/serfa/bin/serfa mcp-headers\"}"
```

Avec un binaire compilé par Cargo, remplacez `$(brew --prefix)/opt/serfa/bin/serfa`
par son chemin absolu.

Dans Claude Code, `/mcp` permet de vérifier la connexion. Les outils disponibles
sont `create_question {id, schema}`, `get_question {id}` et `list_questions`.

Le helper vérifie le serveur à la connexion et fournit l’en-tête
d’authentification. Gardez `127.0.0.1` dans l’URL. Si vous aviez enregistré
Serfa avec `--header` au niveau utilisateur, retirez l’ancienne configuration
avec `claude mcp remove serfa -s user`, puis utilisez la commande ci-dessus.

## Publier une page HTML autonome

Servez l’[annonce d’exemple](examples/quickstart/annonce.html) avec le serveur du
démarrage rapide. Ouvrez le lien imprimé par `publish` pour lire l’annonce.

```sh
serfa publish annonces/notes --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" \
  examples/quickstart/annonce.html
serfa pages annonces/ --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
```

La page reste en base jusqu’à sa suppression. Pour inclure des ressources,
listez leurs chemins après le fichier HTML, relativement à son dossier.
Pour la supprimer de l’instance d’essai :

```sh
serfa unpublish annonces/notes --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
```

Voir le [contrat v4](docs/contract-v4.md).

Quand vous avez fini l’essai, arrêtez ce serveur avec `kill "$serfa_demo_pid"`.
La base d’essai se trouve dans `$serfa_demo_dir`.

## La ligne de commande

La CLI vérifie que le serveur tient le jeton avant de lui envoyer les requêtes.
En usage courant avec l’adresse et la base par défaut :

```sh
serfa list                        # les questions, les plus récentes d’abord
serfa show q1                     # schéma, réponses et lien de la page
serfa list --json                 # les objets du contrat, pour un script
serfa answer q1 '{"jour":"jeudi"}' --comment "Prêt à publier"
serfa answer q1                   # réponse guidée par le schéma, au terminal
serfa watch q1 --after 2
serfa dump ~/serfa-copie.db       # serfa restore recharge une copie SQLite
```

Le serveur conserve les réponses non conformes avec `valid: false` et leurs
erreurs. Chaque réponse est horodatée. Les formats, codes de sortie et autres
commandes sont documentés dans [la référence CLI](docs/cli.md). Les interfaces
HTTP et MCP sont décrites dans les [contrats v3](docs/contract-v3.md) et
[v4](docs/contract-v4.md).

## Le skill agent

[Le skill Serfa](skills/serfa/SKILL.md) décrit comment un agent crée une
question, dépose sa page et attend la réponse. Pour le relier à Claude Code
après une installation Homebrew :

```sh
mkdir -p ~/.claude/skills
ln -sfn "$(brew --prefix)/opt/serfa/share/serfa/skills/serfa" ~/.claude/skills/serfa
```

Depuis un clone, utilisez `ln -sfn "$PWD/skills/serfa" ~/.claude/skills/serfa`.

## Licence

[MIT](LICENSE), comme déclaré dans les métadonnées Cargo. © 2026 BAPMAU SAS.
La licence couvre tout le dépôt : code, exemples et médias.
