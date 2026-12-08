# Politique de sécurité

## Versions prises en charge

Avant la première release stable, les correctifs de sécurité sont apportés à
`main`. Utilisez le dernier build de `main` (Homebrew `--HEAD` ou compilation
depuis les sources). Le prototype Go et les anciens builds ne reçoivent pas de
correctifs.

## Signaler une vulnérabilité en privé

Une fois le signalement privé activé, ouvrez les
[avis de sécurité du dépôt](https://github.com/BAPMAU/serfa/security/advisories)
et choisissez **Report a vulnerability**. Si le bouton est indisponible,
contactez le mainteneur par un canal privé dont vous disposez déjà. Gardez les
détails confidentiels jusqu’à la coordination de la publication. Évitez de
publier le signalement dans une issue, une discussion ou une PR.

Indiquez la version (`serfa --version`) et le commit si connu, le système et
les versions du navigateur ou du client MCP concernés, les étapes minimales
avec des données fictives, le comportement observé et son impact. Expurgez les
extraits de journaux. Omettez le jeton, les cookies, les liens avec leur clé,
les bases et les réponses réelles.

## Périmètre local

Par défaut, Serfa écoute sur `127.0.0.1` et stocke les données dans une base
SQLite locale au compte. Le serveur n’écoute que sur le bouclage :
`serfa serve --addr` refuse au démarrage toute adresse autre que `127.0.0.1`,
`[::1]` ou `localhost`, `0.0.0.0` compris. Pour parler au serveur, utilisez la
CLI : elle vérifie la preuve du serveur avant d’envoyer le jeton. Le helper
`serfa mcp-headers` fait cette vérification à la connexion de Claude Code.
Gardez une adresse IP de bouclage explicite dans la configuration et ouvrez les
liens seulement pendant que votre serveur tourne sur ce port.

| Surface | Accès et précautions |
| --- | --- |
| Liens avec une clé | Le lien de question donne accès à sa question et à ses réponses, y compris pour répondre. Le lien du tableau de bord donne accès à la liste des questions et à leurs liens. Le lien d’une page autonome ouvre cette page et ses ressources. Traitez ces liens comme des accès confidentiels, y compris dans l’historique, les captures et les journaux. |
| Pages de questions | Leur JavaScript partage l’origine de Serfa. Il peut agir sur les questions déjà ouvertes dans ce navigateur et accéder à toutes les questions si le tableau de bord y a été ouvert. Déposez uniquement des pages de confiance. |
| Pages HTML autonomes | Le navigateur les exécute dans un bac à sable avec une origine opaque. Elles sont isolées des pages de questions et du tableau de bord. Elles peuvent charger du contenu externe, qui reçoit les données qu’elles lui envoient. |

Les limites et garanties sont détaillées dans le [contrat v3](docs/contract-v3.md#la-preuve-du-serveur-17)
et le [contrat v4](docs/contract-v4.md#modèle-de-menace).
