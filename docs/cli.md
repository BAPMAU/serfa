# CLI de serfa

Ce que la commande `serfa` promet dans le terminal, à un humain comme à un agent qui n'a pas le MCP. Écrit par le spike #3 (4 novembre 2026), pour la milestone 3. La CLI est un adapter entrant de plus (ADR 0001) : elle s'ajoute au binaire `serfa`, à côté du serveur.

Ce document s'appuie sur trois décisions de la milestone 2, qu'il reprend sans les redéfinir :
- le token par utilisateur et la clé de page (#12, [contrat v2](contract-v2.md), repris tel quel par le [v3](contract-v3.md)) ;
- le contrat d'erreur et ses codes (#11) ;
- l'échappement du contenu non fiable (#17).

Il fixe aussi la forme de `dump` et `restore` (#23) et des commandes de publication du [contrat v4](contract-v4.md).

## Client de l'API HTTP

La CLI est un client de l'API HTTP du serveur qui tourne. Elle n'ouvre jamais la base SQLite.

```mermaid
flowchart LR
  T["serfa list · show · answer · ask · watch · publish · pages · unpublish · dump · restore"] -->|"HTTP + Bearer<br/>loopback seulement"| S["serfa serve<br/>(brew services)"]
  A["Agent · MCP"] -->|/mcp| S
  P["Page · navigateur"] -->|"/questions…"| S
  S --> DB[("~/.serfa/serfa.db")]
  S -.->|"SSE : une réponse est arrivée"| A
```

- **Un seul écrivain.** Le service est le seul process qui ouvre la base. Le verrou d'instance de #11 refuse un second process : un accès direct échouerait pendant que le service tourne, c'est-à-dire tout le temps sous `keep_alive`.
- **Le signal de réponse.** Le flux `events` est réveillé par un signal interne au process serveur. Une réponse postée par la CLI le réveille ; une réponse écrite directement dans la base ne réveillerait aucun agent en attente.
- **Une seule version du schéma.** Après un `brew upgrade`, le binaire sur disque est neuf alors que le service tourne encore sur l'ancien. Par HTTP, la CLI neuve parle au serveur ancien par le contrat ; en accès direct, elle migrerait la base sous ses pieds.
- **Les mêmes règles.** Validation, mode `flag`, quotas, limite de débit et provenance (#17) s'appliquent à la CLI comme aux autres clients.

Le prix : la CLI ne marche que si le service tourne. Sans lui, elle sort en `6` avec le message `serfa does not answer on 127.0.0.1:7777: start it with brew services start serfa`.

### Ce que la CLI envoie, et à qui

- **Le token.** Elle lit le fichier `token` à côté de la base, comme le serveur : `~/.serfa/token` par défaut, ou à côté de `--data PATH` si serfa tourne avec une autre base. Elle envoie `Authorization: Bearer <token>` sur chaque requête. Le token ne passe jamais en argument ni en variable d'environnement : un autre compte lit les lignes de commande avec `ps`. Un fichier absent, illisible, qui n'appartient pas à l'utilisateur ou que d'autres comptes peuvent lire donne le code `7`, comme un lien symbolique, même vers le bon token : la CLI ouvre le fichier sans suivre de lien et vérifie propriétaire et droits sur ce qu'elle a ouvert, pour que rien ne soit substitué entre la vérification et la lecture.
- **L'adresse.** `--addr`, ou la variable `SERFA_ADDR`, par défaut `127.0.0.1:7777`. La CLI n'accepte que `127.0.0.1`, `localhost` ou `[::1]`, suivis au plus d'un port de 1 à 65535 écrit sans zéro de tête : toute autre adresse sort en `2`, et le token ne quitte jamais la machine. Après la preuve du serveur, la CLI épingle `localhost` à l'adresse qui a prouvé (`127.0.0.1` ou `[::1]`) ; Claude Code et le navigateur ne le font pas, d'où le refus de `localhost` par `mcp-headers` et `dashboard`.
- **Le client.** `User-Agent: serfa-cli/<version>`, que le serveur ne retient pas : n'importe qui peut l'écrire. La [provenance](contract-v4.md#provenance-des-réponses-17) d'une réponse que la CLI poste vaut `account_token`, comme pour tout client qui envoie le token.
- **Le serveur squatté** (#17). Un autre compte peut écouter sur le port pendant que serfa est arrêté. Avant d'envoyer le token, chaque commande, `dashboard` comprise, demande au serveur de prouver qu'il le tient (`GET /proof`, [contrat v3](contract-v3.md#la-preuve-du-serveur-17)) : un défi tiré au hasard, auquel seul le porteur du token sait répondre. La preuve porte aussi l'adresse jointe : un relais vers serfa, sur `[::1]` ou sur un autre port, ne prouve rien. Sans preuve, la commande sort en `7` (`server_unverified`), sans avoir envoyé le token ni montré ce que le serveur a dit ; un serfa dégradé (`503`) n'en donne pas non plus, et le message renvoie à son journal. Après la preuve, toutes les requêtes vont à l'adresse qui a prouvé, même quand `localhost` en désigne deux. La preuve coûte un aller-retour de plus par commande, et attend 5 secondes au plus.

## Invocation

```
serfa [serve] [--addr ADDR] [--data PATH]
serfa <commande> [--addr ADDR] [--data PATH] [--json] …
serfa --help | --version
```

- **`serfa` sans commande lance le serveur**, comme aujourd'hui. Les plists que `brew services` a déjà installés lancent `serfa` sans argument : si l'appel nu affichait l'aide, le service tomberait en boucle de crash sous launchd jusqu'au prochain `brew services restart`. La formule passera quand même à `serfa serve` (#13), plus lisible.
- **`serve` n'écoute que sur le bouclage** (#110). Son `--addr` suit la règle de la CLI ci-dessus, puis chaque adresse que l'adresse résout doit être de bouclage : `0.0.0.0`, `[::]`, une adresse du réseau ou un `localhost` que `/etc/hosts` enverrait ailleurs sortent en `2`, avant d'écouter et sans créer ni base ni token. Le garde `Host` ne suffit pas : n'importe quel client du réseau peut écrire `Host: 127.0.0.1`.
- Les options s'écrivent en `--long`. Elles sont acceptées avant comme après la commande. L'ancienne forme à un tiret (`-addr`, `-data`, `-version`), celle de la formule et des plists d'avant la CLI, reste acceptée.
- Une option donnée deux fois garde la dernière valeur : un alias qui fixe `--addr` reste surchargeable.
- `--` termine les options : `serfa show -- -x` lit l'id `-x`. `--json` ne compte que comme option : `--comment --json` est un commentaire.
- `--json` change la sortie standard et la sortie d'erreur (voir « Sortie »), erreurs d'usage comprises.

## Commandes

| Commande | Fait | Route | Succès |
|---|---|---|---|
| `serve [--addr] [--data]` | lance le serveur (MCP et HTTP) | | tourne jusqu'à `SIGTERM` |
| `list` | liste les questions | `GET /questions` (toutes les pages) | `0` |
| `show <id>` | affiche une question, son schéma et ses réponses | `GET /questions/{id}` | `0` |
| `answer <id> [<json> \| -] [--comment TEXTE]` | poste une réponse | `POST /questions/{id}/answers` | `0`, même si la réponse est gardée en `valid: false` |
| `ask <id> --schema <fichier \| -> [--page <fichier>]` | crée une question, et dépose sa page | `POST /questions`, puis `PUT /questions/{id}/page` | `0` |
| `watch <id> [--after N]` | suit les réponses jusqu'à l'interruption | `GET /questions/{id}/events` | `0` sur `SIGTERM` ou un tube fermé, `130` sur `Ctrl-C` |
| `publish <id> <page.html> [<ressource>…]` | publie ou remplace une page autonome | `PUT /pages/{id}` | `0` |
| `pages [<préfixe>]` | liste les pages autonomes | `GET /pages` | `0` |
| `unpublish <id>` | retire une page autonome | `DELETE /pages/{id}` | `0` |
| `dump <fichier>` | copie la base dans un fichier SQLite | `GET /admin/dump` | `0` |
| `restore <fichier>` | remplace la base par une copie | `POST /admin/restore` | `0` |
| `dashboard` | affiche le lien du dashboard | `GET /proof` seule | `0` |
| `mcp-headers` | écrit l'en-tête du MCP pour Claude Code | `GET /proof` seule | `0` |

Chaque commande appelle d'abord `GET /proof`, avant d'envoyer le token (#17).

Aucune commande ne réessaie d'elle-même : un nouvel essai pourrait créer un doublon (#11).

### `list`

Une ligne par question, la plus récente en haut. Le titre vient du `title` du schéma, sinon il reste vide.

```
ID                         ANSWERS  CREATED           TITLE
logo-color-20261103-2215   2        2026-11-03 22:15  Logo color
cli-saisie-20261104-1010   0        2026-11-04 10:10  Saisie d'une réponse
```

Les dates sont en heure locale. La pagination de #11 est suivie jusqu'au bout : `list` affiche toutes les questions.

En `--json` : le tableau des questions du contrat, réponses comprises.

### `show <id>`

```
logo-color-20261103-2215 · Logo color · created 2026-11-03 22:15
The color the logo will use everywhere.

Fields
  color*   one of: blue, red, green     The main color
  note     string                       Anything to add

Answers (2)
  1  2026-11-03 22:35  valid
     {"color": "blue"}
     comment: fine by me
  2  2026-11-03 22:40  invalid: /color must be one of blue, red, green
     {"color": "pink"}

Page: http://127.0.0.1:7777/questions/logo-color-20261103-2215/page?key=…
```

- `*` marque un champ requis. Un schéma qui n'est pas un objet à propriétés s'affiche en JSON indenté, sous `Schema`.
- `Page` n'apparaît que si la question en a une (`HEAD /questions/{id}/page`). C'est son lien à clé (contrat v2), que la CLI calcule avec le token et la même fonction que le serveur, puisqu'ils partagent le binaire. Le token n'y figure pas : la clé n'ouvre que cette question.

En `--json` : la question du contrat.

### `answer <id> [<json> | -] [--comment TEXTE]`

La saisie est détaillée dans « Saisir une réponse ». La CLI affiche la réponse stockée, au format d'une réponse de `show`.

**Mode `flag`.** Une réponse non conforme est gardée par le serveur. La CLI sort en `0`, car elle est enregistrée, et un code d'échec pousserait un script à la renvoyer. En texte, elle écrit chaque écart sur la sortie d'erreur ; en `--json`, la sortie d'erreur reste aux erreurs, et `valid: false` se lit dans la réponse :

```
warning: answer stored with valid: false
  /color: must be one of blue, red, green
```

**Coupure pendant l'envoi.** Si la connexion tombe après l'envoi, la réponse a peut-être été stockée. La CLI le dit (`the answer may have been stored: check with serfa show <id>`) et sort en `6`. Le client HTTP ne réessaie jamais, même sur une coupure qu'il jugerait sûre.

La réponse stockée s'affiche au format de `show`, sans sa position, que le serveur ne renvoie pas.

En `--json` : la réponse stockée, au format du contrat.

### `ask <id> --schema <fichier | -> [--page <fichier>]`

Crée la question. `--schema -` lit le schéma sur l'entrée standard ; sa syntaxe JSON est vérifiée avant l'envoi (code `4`), le serveur juge le reste. Les fichiers sont lus avant toute requête, jusqu'à 1 Mio chacun ; le serveur borne le corps entier (`{"id", "schema"}`) à 1 Mio, et la CLI vérifie cette taille avant l'envoi : ce qui n'est pas un fichier (`/dev/zero`) ou ne se lit pas sort en `2`, un fichier trop gros, vide (la page), une page qui n'affiche rien comme le refuserait le serveur, ou un fichier qui n'est pas en UTF-8 en `4`, sans rien créer. Comme pour une réponse, les blancs que JSON ne connaît pas autour du schéma le rendent invalide. Avec `--page`, la CLI dépose ensuite la page (HTML brut, 1 Mio au plus). L'agent part d'une page d'exemple du skill (`skills/serfa/page.html` pour des valeurs, `briefing.html` pour une décision), comme dans le parcours MCP.

```
created logo-color-20261103-2215
page: http://127.0.0.1:7777/questions/logo-color-20261103-2215/page?key=…
```

Le lien de page est celui que renvoie le dépôt de la page (`PUT /questions/{id}/page`, contrat v2), avec la clé de la question. Si la question est créée mais que le dépôt de la page échoue, la CLI le dit et sort avec le code de l'échec : la question existe, il ne reste qu'à relancer le dépôt par `curl` (`PUT /questions/{id}/page`), juste après un `serfa list` qui a réussi : sans preuve, `curl` porterait le token à qui tient le port. Recréer la question donnerait `question_exists`.

`ask` passe par `POST /questions` ([contrat v3](contract-v3.md#routes-http)), qui reçoit `{id, schema}` comme l'outil MCP `create_question` et répond `201` avec la question. Elle passe par le même cas d'usage que l'outil MCP ; ses erreurs sont celles de l'outil : id invalide, id pris (`409`), schéma invalide. Comme `GET /questions`, elle n'accepte que le token en Bearer : la clé d'une page n'ouvre que les routes de sa question, donc une page répond aux questions, elle n'en crée pas.

En `--json` : la question créée ; avec `--page`, elle porte aussi `page_url`, le lien de sa page, comme dans `GET /questions`. Si le dépôt de la page échoue, la question sort quand même sur la sortie standard, et l'erreur sur la sortie d'erreur.

### `watch <id> [--after N]`

Une ligne par réponse, au fil de l'eau, d'abord celles déjà postées (après les `N` premières), puis chaque nouvelle. La commande tourne jusqu'à `SIGTERM`, sa fin normale (code `0`), `Ctrl-C` (code `130`, pour qu'une boucle du shell s'arrête aussi), ou la coupure du serveur (code `6`, `serfa closed the stream of <id>`, avec la cause). Le flux se lit en lignes terminées par `\n`, `\r\n` ou `\r`, comme SSE le permet. Un événement est borné à 4 Mio : au-delà, le flux n'est pas celui de serfa (un autre process sur le port), et la commande sort en `1`. Un commentaire sur plusieurs lignes y montre ses sauts de ligne en `\u{a}` : une ligne, une réponse.

```
3  2026-11-04 10:12  valid  {"choice": "http"}  comment: ok
```

En `--json` : une réponse du contrat par ligne, la même que le `data` du flux SSE ; un `data` sur plusieurs lignes sort sur une seule. Le skill s'en sert dans un `Monitor`, avec ou sans MCP : `serfa watch <id> --after <N> --json`. Pour attendre une seule réponse : `serfa watch <id> --after <N> --json | head -n 1`. La commande surveille sa sortie standard et sort en `0`, sans message, dès que son lecteur est parti : elle n'attend pas la réponse suivante pour s'en apercevoir.

### Pages autonomes (#75)

```sh
serfa publish rapports/demo/2026-11-23 ./rapport.html figures styles.css
serfa pages rapports/demo/ --json
serfa unpublish rapports/demo/2026-11-23
```

`publish` publie le HTML sous le nom `index.html` et conserve les chemins relatifs des ressources explicitement nommées. Un répertoire nommé inclut son arborescence. La CLI refuse les chemins extérieurs au dossier du HTML et ouvre le HTML, les dossiers qui y mènent et les ressources sans traverser de lien symbolique, hors les alias `/tmp` et `/var` de macOS. Avant d'envoyer la page, elle refuse (code `4`) un fichier qui n'est pas ordinaire ou dont l'extension ne figure pas au [contrat v4](contract-v4.md#routes-http), et une page au-delà de 64 Mio ou de 1 000 fichiers. Le serveur refuse ensuite (code `4`) un `index.html` qui n'affiche rien. Elle signale sur la sortie d'erreur les références `src` ou `href` relatives absentes du tar : une URL absolue, un chemin qui commence par `/` (`//hôte/…` compris), un fragment seul ou une référence vide ne l'est pas.

Le lien imprimé utilise l'adresse numérique qui a réussi la preuve du serveur. La sortie `--json` de `publish` contient `url`. Un id existant conserve son URL et reçoit un nouveau jeu de fichiers en une seule opération. La page reste en ligne jusqu'à sa suppression.

`pages` présente les pages dans l'ordre du serveur et peut filtrer les ids par préfixe. `--json` imprime le tableau du [contrat v4](contract-v4.md#routes-http). `unpublish` est silencieux en cas de succès et imprime l'id supprimé avec `--json`. Un id absent donne le code de sortie `3`.

### `dashboard` (#34)

Affiche `http://<adresse>/#key=<clé du dashboard>` sur la sortie standard, rien d'autre ([`dashboard.md`](dashboard.md#ce-que-serfa-dashboard-calcule-34)). La clé vient du token par `serfa::token::dashboard_key`, la fonction du serveur. La commande n'appelle le serveur que pour sa preuve (#17) : un lien vers un port squatté donnerait la clé au squatteur, dont la page lirait le fragment. L'adresse reste celle de `--addr` telle qu'écrite, mais jamais `localhost` (code `2`) : le navigateur le résout à chaque fois et peut joindre `[::1]`, où un autre compte peut écouter pendant que serfa tourne sur `127.0.0.1` (#17). Elle n'ouvre pas le navigateur (`open <lien>` montrerait la clé à `ps`), ne prend pas `--json`, et un agent ne la lance pas : le lien finirait dans sa conversation.

### `mcp-headers` (#17)

Le `headersHelper` de Claude Code : la commande que Claude Code lance à chaque connexion au MCP, et de nouveau sur un `401`, pour obtenir ses en-têtes. Elle vérifie la preuve du serveur, puis écrit `{"Authorization":"Bearer <token>"}` sur la sortie standard, et rien en cas d'échec (codes de sortie de la table). Le serveur vérifié est celui de `CLAUDE_CODE_MCP_SERVER_URL`, l'URL que Claude Code va joindre, sinon `--addr`. Le MCP se branche ainsi, avec le chemin absolu du binaire : un Claude Code lancé depuis le Dock n'a pas forcément le préfixe de Homebrew dans son `PATH`.

```sh
claude mcp add-json -s user serfa "{\"type\":\"http\",\"url\":\"http://127.0.0.1:7777/mcp\",\"headersHelper\":\"$(brew --prefix)/opt/serfa/bin/serfa mcp-headers\"}"
```

Le token ne passe plus en argument de `claude mcp add` (lisible par `ps`), ni dans `~/.claude.json`. La commande ne prend pas `--json`, puisqu'elle écrit déjà du JSON. Un agent ne la lance pas : le token finirait dans sa conversation.

### `dump <fichier>` et `restore <fichier>` (#23)

Une copie exacte de la base, au format SQLite, pour faire le ménage à la main : serfa ne purge rien (#14). Les deux commandes passent par l'API, service lancé, comme les autres.

```
serfa dump ~/serfa-2026-11-04.db
dumped 42 questions, 57 answers, 12 pages to /Users/me/serfa-2026-11-04.db
```

- **`dump`.** Le serveur écrit une copie cohérente par `VACUUM INTO` dans un fichier temporaire de son dossier de données, la renvoie en `application/vnd.sqlite3`, puis l'efface. La CLI crée le fichier en 0600, car il contient tout, et refuse d'en écraser un existant (code `2`, avant toute requête). Elle l'écrit d'abord dans un fichier caché à côté (`.<nom>.serfa-partial-<pid>`), qui ne devient le fichier demandé qu'une fois la copie entière, et qu'elle efface si le transfert échoue ou si `Ctrl-C` ou `SIGTERM` l'interrompt (code `130`). `serfa dump -` est refusé : la copie va dans un fichier. Les nombres affichés sont lus dans la copie elle-même, ouverte en lecture seule : la CLI n'ouvre jamais la base que sert serfa. En `--json` : `{"questions", "answers", "pages", "file"}`.
- **`restore` remplace toute la base.** La CLI envoie le fichier ; il n'y a pas de fusion. Le serveur lit la copie en lecture seule de bout en bout, et ne l'écrit jamais, qu'il l'accepte ou non :
  - **sa forme** : elle doit définir exactement ce que définit serfa (ses deux tables, leur index, mot pour mot : le même texte dans toutes les versions). Une table refaite à la main, une colonne générée, une table virtuelle, une vue, un trigger ou un index en plus sont refusés avant que rien ne soit lu ;
  - **elle doit être entière** : une copie en mode WAL, dont les dernières écritures peuvent dormir dans un `-wal` qui n'a pas suivi, est refusée (`sqlite3 <copie> 'PRAGMA journal_mode=DELETE'` la rend entière) ;
  - **la vérification d'un démarrage** (#53, #60) : base saine (`quick_check`), d'un schéma SQL connu. Une copie d'un schéma plus récent est refusée (`request_invalid`, code `4`) ;
  - **chaque ligne**, recopiée une à une dans une base neuve faite par le schéma de serfa, clés étrangères actives, ce qui vaut migration pour une copie plus ancienne. Une ligne qu'aucune version de serfa n'a écrite est refusée : un texte mis en BLOB, un JSON illisible, un schéma que serfa ne sait pas compiler même sans le mode strict (`{"type": 12}`), un id vide ou qui contient un NUL, une page vide ou de plus de 1 Mio, une date qui n'est pas RFC 3339, un `valid` qui contredit ses `errors`, un numéro de réponse (`seq`) hors de 1 à 2³² − 1, une réponse sans question (clé étrangère), un id en double. La copie doit aussi être en UTF-8, comme toutes celles de serfa : lue depuis l'UTF-16, un caractère invalide serait remplacé sans un mot. Les règles plus récentes que la ligne ne s'y appliquent pas : un id ou un commentaire d'avant #46, un schéma d'avant le mode strict, se restaurent tels quels, joignables comme ils l'étaient (choix de Baptou : le `.bak` d'une base ancienne se restaure toujours).

  Puis :
  1. il écrit une copie de la base en place, par `VACUUM INTO`, d'abord sous un nom temporaire, puis dans `serfa.db.<AAAAMMJJ-HHMMSS>.bak` en 0600, à côté de la base (suffixe `-2`, `-3`… si deux restores tombent dans la même seconde) : une copie coupée (disque plein, serfa tué) ne passe jamais pour entière, et si le chargement échoue ensuite, le `.bak`, inutile puisque la base n'a pas changé, est effacé ;
  2. il charge le fichier reçu à la place de la base en place, par l'API de sauvegarde en ligne de SQLite, sans arrêter le service ;
  3. il ferme les flux `events` ouverts, les positions des réponses n'y correspondant plus, et la CLI affiche le chemin de la copie. En `--json` : la réponse de la route, `{"questions", "answers", "pages", "backup"}`.

  ```
  serfa restore ~/serfa-trie.db
  restored 30 questions, 41 answers, 9 pages; the previous base is in /Users/me/.serfa/serfa.db.20261104-113012.bak
  ```

  Une question absente de la copie disparaît, et son id redevient libre. Les réponses arrivées entre le `dump` et le `restore` sont perdues, sauf dans la copie `.bak` : un `restore` se défait par un `restore` de cette copie. Les `created_at`, `valid` et `errors` ressortent tels quels, sans revalidation : le verdict d'une réponse ne change jamais (#11). La [provenance](contract-v4.md#provenance-des-réponses-17) est conservée et vaut `unknown` pour les sauvegardes qui ne l'enregistraient pas. Les liens à clé restent valables, car le token ne vit pas dans la base.
- **Pas de restore partiel** pour l'instant : `restore` charge toute la copie.

**Faire le ménage.** `serfa dump`, puis tri de la copie avec `sqlite3`, en supprimant les réponses avant leur question (la clé étrangère n'a pas de `ON DELETE CASCADE`), puis `serfa restore` de la copie triée. Le tri suit le schéma SQL interne, qui peut changer d'une version à l'autre : on trie une copie faite par la version installée, et on la recharge aussitôt.

Les deux routes n'acceptent que le token en Bearer, comme `POST /questions`. `POST /admin/restore` a sa propre limite de corps, 1 Gio, écrit sur disque au fil de l'eau (dans un fichier temporaire du dossier de la base, en 0600, effacé ensuite, et au prochain démarrage si serfa a été tué entre-temps) et jamais gardé en mémoire ; `dump` envoie sa copie au fil de l'eau, sans la garder en mémoire non plus. Un fichier vide, qui n'est pas une base SQLite saine, ou sans les tables de serfa, est refusé en `request_invalid` sans rien toucher. Un disque plein (ou un quota atteint), à quelque étape que ce soit (réception du corps, base neuve, `.bak`, chargement, copie d'un `dump`), ou une base occupée, sort en `storage_unavailable` (code `6`, à réessayer), la base en place intacte.

**La place sur le disque.** Un `restore` occupe, le temps de l'opération, environ quatre fois la taille de la copie dans le dossier de la base : le corps reçu, la base neuve, le `.bak` de la base en place, et la base chargée. Un `dump` y occupe une fois la taille de la base, le temps de l'envoi.

## Saisir une réponse

| Forme | Exemple | Pour |
|---|---|---|
| JSON en argument | `serfa answer q1 '{"color": "blue"}'` | un agent, un script, une réponse courte |
| entrée standard | `serfa answer q1 - < reponse.json`, `jq … \| serfa answer q1 -` | un fichier, un pipe, une réponse longue |
| commentaire seul | `serfa answer q1 --comment "je ne sais pas"` | répondre sans valeur |
| prompt interactif | `serfa answer q1` dans un terminal | un humain |

- `--comment` s'ajoute à chacune des formes. Il faut au moins une valeur ou un commentaire, comme dans le contrat.
- La valeur passée en argument ou sur l'entrée standard est envoyée telle quelle, octets compris, sans validation locale : le serveur juge, en mode `flag`. Seule sa syntaxe JSON est vérifiée avant l'envoi (code `4`), pour qu'elle ne puisse pas ajouter un champ au corps ; les blancs que JSON ne connaît pas (une espace insécable) la rendent invalide.
- L'entrée standard est lue jusqu'à 1 Mio, la taille que le serveur accepte : au-delà, sortie en `4` sans rien envoyer. Un argument qui n'est pas en UTF-8 sort aussi en `4`.
- Un nombre négatif s'écrit tel quel : `serfa answer q1 -3` n'est pas une option.
- Sans valeur, sans `--comment` et hors terminal, la CLI sort en `2` : elle n'attend jamais une saisie qui ne viendra pas.

### Le prompt interactif

Quand l'entrée standard est un terminal et que la commande n'a ni valeur ni `--comment`, la CLI construit le prompt à partir du schéma, avec les règles du formulaire de la page d'exemple `page.html` :

```
Logo color
The color the logo will use everywhere.

color* — The main color
  1) blue
  2) red
  3) green
> 1
note — Anything to add (Enter to skip)
>
comment (Enter to skip)
> fine by me

{"color": "blue"}
send? [Y/n]
```

- Les champs viennent dans l'ordre du schéma ; `*` marque un champ requis, qu'Entrée ne passe pas.
- `enum` donne un choix numéroté, `boolean` un `y/n`, `integer` et `number` un nombre relu jusqu'à ce qu'il soit valide, `string` une ligne prise telle quelle, espaces compris, comme dans `page.html` : seule une ligne vide compte comme absente.
- Un champ d'un autre type (tableau, objet imbriqué), ou un schéma qui n'est pas un objet à propriétés, se saisit en JSON, comme dans `page.html`.
- Avant l'envoi, la CLI montre la valeur et demande confirmation.
- `Ctrl-C` ou `Ctrl-D` abandonne sans rien envoyer (code `130`), comme `n` à `send?`. Un `Ctrl-D` donne l'erreur `interrupted` (`nothing sent`) ; un `Ctrl-C` coupe le process, que le shell rapporte en `130`.
- Sans aucune valeur, le commentaire devient requis : le prompt ne propose jamais d'envoyer une réponse vide. Une ligne qui n'est pas en UTF-8 (un terminal en Latin-1) est redemandée.
- Le prompt s'écrit sur la sortie d'erreur ; la sortie standard ne porte que la réponse stockée, comme pour les autres formes.
- Les règles viennent de `skills/serfa/page.html` : le schéma n'est un formulaire que s'il est un objet à `properties` ; un champ vide est omis, et une réponse sans aucun champ part sans valeur, le commentaire seul.

## Sortie

- **Texte** par défaut, pour un humain. Les couleurs ne s'appliquent que si la sortie est un terminal et que `NO_COLOR` n'est pas posée.
- **`--json`** : la sortie standard porte exactement les objets du contrat, sans texte autour. Un script ne lit que cette forme ; le texte peut changer d'une version à l'autre.
- **Les erreurs** vont sur la sortie d'erreur. En `--json`, elles y suivent le format du contrat d'erreur de #11 : `{"error": {"code", "message", "request_id", "details"}}`. Une erreur que la CLI constate elle-même (usage, serveur injoignable, token refusé avant l'envoi) n'a pas de `request_id` : aucune requête ne la nomme. En texte, une ligne `serfa: <message>`, avec le `request_id` pour une erreur `internal` seulement, puis les `details`.

### Contenu non fiable (#17)

Les ids, les schémas (`title`, `description`, noms de champs, valeurs d'`enum`), les réponses, les commentaires et les messages du serveur viennent de clients non fiables. Une séquence ANSI ou OSC qui atteindrait le terminal pourrait réécrire l'écran, changer le titre de la fenêtre, forger un lien ou injecter dans le presse-papiers.

**En texte**, la CLI remplace par leur forme visible `\u{…}` :
- les caractères de contrôle C0 (U+0000 à U+001F), sauf le saut de ligne dans un commentaire ;
- DEL (U+007F) et les contrôles C1 (U+0080 à U+009F), dont `U+009B`, le CSI sur 8 bits ;
- les contrôles bidirectionnels (U+061C, U+200E, U+200F, U+202A à U+202E, U+2066 à U+2069), qui font afficher un texte dans un autre ordre que celui où il est lu ;
- les séparateurs de ligne et de paragraphe (U+2028, U+2029), sur lesquels certains terminaux passent à la ligne.

Un commentaire sur plusieurs lignes reste lisible : ses lignes suivantes sont indentées sous la réponse, pour qu'aucune ne puisse se faire passer pour une autre réponse. Partout ailleurs, messages d'erreur compris, un saut de ligne s'affiche `\u{a}`.

Une réponse imbriquée aussi profond que le serveur l'accepte ne gêne pas l'affichage : la CLI garde les valeurs en JSON brut et ne les analyse pas récursivement.

**En `--json`**, serde_json échappe déjà C0. La CLI échappe en plus DEL, C1, les contrôles bidirectionnels et U+2028, U+2029 en `\uXXXX`. La valeur JSON ne change pas ; seuls ses octets diffèrent.

L'échappement s'applique toujours, que la sortie soit un terminal ou non : un fichier de sortie finit souvent affiché par `cat`.

## Erreurs et codes de sortie

Les codes reprennent les catégories de #11 : usage, introuvable, invalide, conflit, serveur injoignable, interne. Le `7` s'y ajoute, pour le token de #12. La table `code` → HTTP / MCP / CLI du [contrat d'erreur](errors.md) fait foi ; celle-ci la regroupe par code de sortie.

| Sortie | Sens | `code` du contrat |
|---|---|---|
| `0` | succès, réponse en `valid: false` comprise | |
| `1` | erreur interne, réponse inattendue du serveur, ou sortie standard en échec (un tube fermé, lui, sort en `0`) | `internal`, `route_not_found`, `method_not_allowed`, `session_not_found` |
| `2` | usage : commande, option ou argument invalide, adresse non loopback, saisie absente hors terminal | `usage` (CLI seule) |
| `3` | question ou page introuvable | `question_not_found`, `page_not_found` |
| `4` | contenu refusé : JSON illisible, id invalide, schéma invalide, réponse vide, page trop grosse, copie d'une version plus récente | `request_invalid`, `schema_invalid`, `answer_empty`, `payload_too_large` |
| `5` | conflit : l'id est déjà pris | `question_exists` |
| `6` | serveur injoignable ou indisponible, à réessayer plus tard | `server_unreachable` (CLI seule), `storage_unavailable`, `rate_limited` |
| `7` | non autorisé : token absent, illisible, d'un autre compte, ou refusé ; serveur qui n'a pas prouvé qu'il tient le token | `unauthorized`, `forbidden_origin`, `server_unverified` (CLI seule) |
| `130` | interrompu (`Ctrl-C`), prompt abandonné, `dump` coupé | `interrupted` (CLI seule) |

Les codes `1` à `7` restent sous 64, la plage de `sysexits.h`, et sous 126, où commencent ceux du shell. Un `code` inconnu de la CLI, venu d'un serveur plus récent, donne `1`. La correspondance est `Code::exit_code` (`server/src/error.rs`), un `match` exhaustif sans branche `_` : un nouveau `code` ne compile pas tant qu'il n'a pas sa sortie.

## Ce qui change hors de la CLI

- **Le contrat** gagne trois routes, réservées au token en Bearer : `POST /questions` (voir `ask`, écrite dans le v3), `GET /admin/dump` et `POST /admin/restore` (voir `dump`).
- **La formule** lance `serfa serve` (#13).
- **Le README** décrit les commandes ; le skill `skills/serfa` donne le parcours par la CLI à un agent qui n'a pas le MCP.
- **Les dépendances.** Le client HTTP est `reqwest`, sans ses features par défaut, déjà en dépendance de développement : `hyper` et `tokio` sont déjà dans le binaire. La taille du binaire se mesure avant et après : celle de `target/release/serfa`, après `cargo build --release`.

## Choix tranchés par Baptou

| Sujet | Choix | Écarté, et pourquoi |
|---|---|---|
| Client ou accès direct | client de l'API HTTP du serveur qui tourne, token en Bearer, pour toutes les commandes | l'accès direct à la base : refusé par le verrou d'instance de #11 tant que le service tourne, il ne réveille pas l'agent qui attend une réponse et contourne les règles du serveur ; l'hybride (direct si le service est arrêté) : deux chemins de code pour un cas rare sous `keep_alive` |
| Saisie d'une réponse | JSON en argument ou sur l'entrée standard, et un prompt guidé au terminal tiré du schéma, en deux issues | JSON seul : un humain au terminal devrait écrire du JSON ; `$EDITOR` prérempli : on y écrit encore du JSON, et un `enum` n'y est qu'un commentaire |
| Créer une question depuis la CLI | route `POST /questions` `{id, schema}`, l'entrée de l'outil MCP | une CLI qui parle MCP : un second protocole et un client MCP dans le binaire ; pas de `ask` : un agent sans MCP ne pourrait pas poser de question |
| Format du dump (#23) | copie exacte du fichier SQLite, pour itérer vite | JSON Lines, plus facile à trier à la main mais à sérialiser et à tenir stable ; à revoir si le tri par `sqlite3` gêne |
| Restore partiel (#23) | aucun pour l'instant : `restore` remplace toute la base par la copie, après en avoir gardé une copie `.bak` | filtres `--id`, `--since`, `--until` |
| Règles d'une ligne restaurée (#54, 15 novembre 2026) | ce qu'une version de serfa a pu écrire : le reste est refusé, les règles plus récentes que la ligne ne s'y appliquent pas | les règles d'aujourd'hui (id et commentaire de #46, schéma strict) : une base plus ancienne, son `.bak` compris, ne se restaurerait plus sans nettoyage ; la confiance dans la copie : un schéma qui ne compile pas ferait échouer chaque réponse |

## Issues d'implémentation

Sur la milestone 3, dans l'ordre :

| Issue | Tranche | Bloquée par |
|---|---|---|
| #25 | socle, `serve`, `list` et `show` : client HTTP, token, `--json`, échappement, codes de sortie | #11, #13 |
| #26 | `answer` en JSON (argument, entrée standard) | #25 |
| #28 | `answer` en prompt guidé | #26 |
| #27 | `POST /questions` et `ask` | #25 |
| #29 | `watch` | #25 |
| #23 | `dump` et `restore` | #25 |
| #30 | le skill par la CLI, sans MCP | #27, #29 |
