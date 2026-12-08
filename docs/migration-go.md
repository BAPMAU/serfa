# Migrer du prototype Go vers Serfa en Rust

Si le prototype a été installé avec Homebrew, réinstallez depuis `main` puis
redémarrez le service.

```sh
brew reinstall --HEAD serfa
brew services restart serfa
```

Le serveur Rust démarre avec une base SQLite dans `~/.serfa/serfa.db`. Il
n’importe pas les questions et réponses de `~/.serfa/store.json` et ne lit plus
ce fichier : supprimez-le, ou conservez-le à part si vous avez besoin des données
du prototype.

La connexion MCP configurée pour le prototype n’envoie pas le jeton requis
par le serveur Rust. L’enregistrement local prend le dessus sur une
configuration utilisateur. Retirez-le depuis le projet où vous l’avez créé,
puis suivez [la configuration MCP du README](../README.md#brancher-le-mcp).

```sh
claude mcp remove serfa -s local
```
