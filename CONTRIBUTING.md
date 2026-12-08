# Contribuer à serfa

## Rejouer la CI depuis un clone propre

Installez Git, [rustup](https://rustup.rs/), un compilateur C (pour SQLite embarqué, `build-essential` sur Ubuntu ou les outils en ligne de commande de Xcode sur macOS), Node.js avec npm et Google Chrome. La version de Rust, avec `rustfmt` et `clippy`, est déclarée dans [`rust-toolchain.toml`](rust-toolchain.toml) : rustup l’installe à la première commande `cargo` du clone. La version de Node.js est déclarée dans [`.node-version`](.node-version). Si vous utilisez `fnm`, lancez `fnm install "$(cat .node-version)"` puis `fnm use "$(cat .node-version)"` depuis le clone.

```sh
git clone https://github.com/bapmau/serfa.git
cd serfa
rustc --version
node --version
```

Dans [la CI](.github/workflows/ci.yml), `test` exécute ces commandes depuis la racine du dépôt. Les tests de formulaires utilisent le canal `chrome` de Playwright en mode headless et simulent les requêtes de la page. Google Chrome doit être installé à son emplacement standard. `npm ci` installe la version verrouillée de `playwright-core`. Le dashboard est testé directement par Node.js. Le dernier test vérifie que chaque commande des workflows figure dans ce fichier.

```sh
(cd server/tests/browser && npm ci --include=dev --no-audit && npm test)
cargo test --locked
node --test server/tests/dashboard.test.mjs
node --test server/tests/contributing.test.mjs
```

Le check `rust` exécute les commandes suivantes. Les checks requis sur `main` portent les noms des jobs `test` et `rust` : un renommage se décide avec un mainteneur, qui met à jour les checks requis.

```sh
git ls-files -z | xargs -0 -I{} find {} -size +512k | awk '{ print } END { exit (NR > 0) }'
cargo fmt --check
cargo build --locked
cargo clippy --all-targets --locked -- -D warnings
```

Les tests Rust d’intégration ouvrent des ports locaux. Un clone, les outils ci-dessus et l’accès aux registres de dépendances suffisent pour rejouer les checks.

## Plateformes et installation

- **Ubuntu 24.04 x64** : la CI vérifie la compilation depuis les sources, les tests Rust et Node.js, les formulaires dans Google Chrome fourni par l’image du runner, le formatage et Clippy.
- **macOS avec Homebrew** : la [procédure de release](docs/release.md#répéter-linstallation-avant-publication) décrit le test d’installation de la formule sur un Mac propre. Pour vérifier le canal de développement publié sur `main`, utilisez macOS avec Homebrew et les outils en ligne de commande de Xcode. Le tap doit être accessible. Homebrew compile la formule avec son propre Rust, pas avec la version de `rust-toolchain.toml`.

  ```sh
  brew tap bapmau/serfa https://github.com/bapmau/serfa
  brew install --HEAD serfa
  brew test serfa
  ```

Toute autre cible d’installation reste à valider avant d’être annoncée.

## Mises à jour et avis de sécurité

La [configuration de Dependabot](.github/dependabot.yml) couvre Cargo, npm et les actions GitHub. Les PR automatiques de mise à jour des versions sont en pause au lancement. Les workflows d’audit restent actifs. Les mises à jour d’actions conservent un SHA complet issu du dépôt officiel. Vérifiez le tag et le commit upstream lors de la revue.

Le test `mcp_responses_match_the_reference` de `server/tests/contract.rs` compare les réponses MCP (`initialize` pour chaque version de protocole, `notifications/initialized`, `tools/list`, `tools/call` en succès et en erreur) à la référence [`server/tests/mcp-responses.json`](server/tests/mcp-responses.json). Les identifiants de requête, les dates, la session et la version de serfa y sont remplacés par des marqueurs. Une montée de `rmcp` ou un changement de serfa qui modifie une réponse le fait échouer, tout comme une version de protocole ajoutée ou retirée par le SDK. Si le changement est voulu, régénérez la référence et relisez son diff dans la PR :

```sh
SERFA_MCP_REFERENCE=write cargo test --locked --test contract mcp_responses_match_the_reference
```

Le [workflow d’audit](.github/workflows/dependency-audit.yml) analyse les lockfiles sur les PR vers `main`, sur les pushes dans `main` et chaque semaine. `cargo audit` utilise la base RustSec courante et échoue sur les vulnérabilités connues. Ses avertissements informatifs sont à examiner dans le journal. `npm audit` inclut les dépendances de développement et échoue dès le niveau `low`. Les audits publient leurs propres statuts en complément des deux checks requis.

```sh
cargo install --locked --version 0.23.0 cargo-audit
cargo audit --file Cargo.lock
(cd server/tests/browser && npm audit --package-lock-only --include=dev --audit-level=low)
```

Pour chaque nouvel avis, relevez son identifiant et le chemin de dépendance concerné, vérifiez l’impact sur serfa, puis privilégiez une mise à jour qui corrige l’avis et rejouez l’audit et les tests. Utilisez un canal privé si le signalement contient des détails sensibles. Si la correction doit attendre, consignez l’identifiant, le motif, les mesures de réduction du risque et une date de réexamen dans un suivi approuvé par un mainteneur. Toute exception RustSec se limite à un identifiant dans `.cargo/audit.toml`, avec ce suivi. Pour npm, gardez l’avis visible dans le résultat du workflow jusqu’à sa résolution.

## Monter jsonschema

serfa recompile le schéma d’une question à chaque réponse : une version de `jsonschema` qui juge autrement change le sens des questions déjà posées. Les verdicts stockés ne bougent pas, mais les prochaines réponses, si. Toute montée de `jsonschema` ou de `referencing` passe donc par le banc des verdicts, [`tools/verdicts`](tools/verdicts). Dependabot propose leurs mises à jour de version dans une même PR (un avis de sécurité, lui, peut n’en monter qu’un) : `referencing` fournit à `server/src/schema.rs` les méta-schémas que `jsonschema` embarque.

Le banc compile `server/src/schema.rs` deux fois, contre la version de `tools/verdicts/old/Cargo.toml` et celle de `tools/verdicts/new/Cargo.toml`. Il lance ensuite les deux sur la [JSON-Schema-Test-Suite](https://github.com/json-schema-org/JSON-Schema-Test-Suite) et sur `tools/verdicts/cases`. Chaque cas passe en 2020-12 tel quel (sans `$schema`, c’est le défaut de serfa), puis avec le `$schema` de 2019-09, draft-07, draft-06 et draft-04, à la place du sien, quelle que soit sa `compatibility` : une question peut porter n’importe quel schéma. Le banc liste chaque verdict qui change, avec le draft, le fichier et la description : un schéma désormais accepté ou refusé, une réponse désormais valide ou invalide. Il a son propre workspace : la CI ne le compile pas.

1. Dans `old/Cargo.toml`, mettez les versions exactes de `jsonschema` et `referencing` de `Cargo.lock` sur `main`. Dans `new/Cargo.toml`, mettez celles de la montée.
2. Si la montée modifie `server/src/schema.rs` et que l’ancien côté ne compile plus, copiez l’adaptateur de `main` (`git show origin/main:server/src/schema.rs > tools/verdicts/old/schema.rs`), et faites pointer le `path` de `[lib]` de `old/Cargo.toml` vers `schema.rs`.
3. Ajoutez à `cases/` un fichier pour la montée, au format de la suite, sans `$schema`, avec un cas par correctif du changelog. Le paquet de `jsonschema` publié sur crates.io ne contient pas de changelog. Lisez-le avec `gh api repos/Stranger6667/jsonschema/contents/CHANGELOG.md -H "Accept: application/vnd.github.raw"`.
4. Lancez le banc. Au premier lancement, il clone la suite au commit épinglé dans `run.sh`, puis il ne la télécharge plus. Pour monter la suite, changez ce commit.

```sh
tools/verdicts/run.sh
```

Listez dans la PR chaque verdict qui change, avec sa cause dans le changelog. Les mainteneurs valident ces changements de comportement lors de la revue. Sans changement de verdict, la montée suit le chemin ordinaire. Dans le banc, Cargo unifie les dépendances que les deux côtés acceptent en commun, comme `regex` : l’ancien côté tourne avec le `regex` qu’exige la nouvelle version, pas forcément avec celui de `main`. Tel qu’il est commité, le banc rejoue la montée de 0.60.2 à 0.63.1 et retrouve les 118 changements de verdict attendus (un par cas et par draft), dont 16 tirés de la suite.
