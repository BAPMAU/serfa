# Contrat d'erreur de serfa

Ce que serfa répond quand il refuse ou échoue, sur toutes ses interfaces : HTTP, MCP, CLI, et les pages qui les lisent (page de question, dashboard). Écrit par #11. Il complète le [contrat v3](contract-v3.md).

## Le format

Une erreur est un seul objet JSON, le même partout :

```json
{"error": {
  "code": "request_invalid",
  "message": "invalid answer",
  "request_id": "6909f2a1-2a",
  "details": [{"path": "/comment", "message": "must be a string"}]
}}
```

| Champ | Toujours | Sens |
|---|---|---|
| `code` | oui | ce que le client teste. Stable : un code ne change ni de nom ni de sens. |
| `message` | oui | pour un humain, en anglais. Il peut changer d'une version à l'autre : un client ne le teste pas. |
| `request_id` | oui | nomme la requête dans le journal de serfa : un humain le cite pour retrouver la cause d'une erreur interne. Un préfixe tiré au hasard à chaque démarrage, puis un compteur. |
| `details` | non | les parties fautives de la requête : `path`, un JSON Pointer dans le corps (HTTP) ou dans les arguments de l'outil (MCP), et `message`. |

Une erreur interne n'expose jamais un chemin du serveur ni un message système. Sa cause part dans le journal, avec le `request_id` rendu au client.

## Par interface

- **HTTP** : le statut de la table, `Content-Type: application/json`, l'objet en corps. Un `401` porte aussi `WWW-Authenticate: Bearer`.
- **MCP** : une erreur d'outil est un résultat `isError: true`, dont `structuredContent` est l'objet, et le texte le même objet sérialisé. serfa lit lui-même les arguments d'un outil : un argument absent, en trop ou mal typé est un `request_invalid` dont `details` nomme l'argument (`/id`). Ce qui est refusé avant l'outil reçoit l'erreur HTTP de `/mcp`, avec le même corps et le statut de son code : le token, `Host` et `Origin` par serfa ; `Accept`, `Content-Type`, un corps illisible, la version du protocole, une méthode HTTP non servie, une session inconnue et un corps trop gros par le SDK, dont serfa garde le texte comme message (il dit au client quoi corriger). Un client MCP rouvre une session sur le `404` de `session_not_found`. Une erreur JSON-RPC (méthode ou outil inconnu) reste au format JSON-RPC, celui que le protocole impose.
- **Les pages du skill** (`page.html`, `briefing.html`) affichent le message, puis chaque détail (`chemin : message`), et le `request_id` d'une erreur interne : un humain voit pourquoi sa réponse est refusée.
- **CLI** : le code de sortie de la table, le message sur la sortie d'erreur, et l'objet entier en `--json` ([CLI](cli.md#erreurs-et-codes-de-sortie)). Quatre codes n'existent que dans la CLI : ils ne passent jamais sur le réseau.

## La table

Chaque `code` a un seul statut HTTP et un seul code de sortie. Dans le serveur, chaque correspondance est un `match` exhaustif, sans branche `_` (`server/src/error.rs`) : un nouveau code ne compile pas tant qu'il n'a pas sa ligne. Un test vérifie que cette table dit la même chose que le code.

| `code` | HTTP | MCP | CLI | Quand |
|---|---|---|---|---|
| `request_invalid` | 400 | outil, HTTP | 4 | corps illisible ou qui n'est pas l'objet attendu, champ inconnu, id hors règle, commentaire trop long ou avec un contrôle, id du chemin mal encodé, `?after=` qui n'est pas un nombre, page vide, qui n'affiche rien (son `<body>` lu ne contient ni élément ni texte) ou pas en UTF-8 ; argument d'outil absent, en trop ou mal typé ; membre en double dans un message MCP ; `answer` ou `schema` de plus de 64 niveaux ; `Accept`, `Content-Type` ou version MCP refusés |
| `unauthorized` | 401 | HTTP | 7 | token absent ou faux, clé de page fausse |
| `forbidden_origin` | 403 | HTTP | 7 | `Host` qui n'est pas un hôte loopback suivi au plus d'un port, ou en double, cible en forme absolue, écriture dont l'`Origin` n'est pas serfa |
| `question_not_found` | 404 | outil | 3 | aucune question n'a cet id |
| `page_not_found` | 404 | — | 3 | la question n'a pas de page |
| `route_not_found` | 404 | — | 1 | route inconnue ; pour la CLI, un serveur plus ancien qu'elle |
| `session_not_found` | 404 | HTTP | 1 | session MCP inconnue ou expirée : le client en ouvre une autre |
| `method_not_allowed` | 405 | HTTP | 1 | route connue, méthode non permise |
| `question_exists` | 409 | outil | 5 | l'id est déjà pris : une question est immuable |
| `payload_too_large` | 413 | HTTP | 4 | corps ou page trop gros |
| `schema_invalid` | 422 | outil | 4 | le schéma n'est pas un JSON Schema utilisable, porte un mot-clé inconnu (chemin dans `details`), ou vaut `false` |
| `answer_empty` | 422 | — | 4 | ni `answer` ni `comment` |
| `rate_limited` | 429 | HTTP | 6 | trop de requêtes : réessayer plus tard (#17) |
| `internal` | 500 | outil, HTTP | 1 | erreur de serfa ; la cause est dans le journal |
| `storage_unavailable` | 503 | outil, HTTP | 6 | base occupée ou disque plein : réessayer plus tard ; mode dégradé (base ou token illisible au démarrage) : corriger la cause, donnée par le journal, puis redémarrer serfa |
| `usage` | — | — | 2 | CLI seule : commande, option ou argument invalide |
| `server_unreachable` | — | — | 6 | CLI seule : serfa ne répond pas à l'adresse |
| `server_unverified` | — | — | 7 | CLI seule : le serveur à l'adresse n'a pas prouvé qu'il tient le token (`GET /proof`, #17), qui n'est donc pas envoyé : un autre compte écoute sur le port, ou serfa y tourne avec une autre base, ou dans une version plus ancienne |
| `interrupted` | — | — | 130 | CLI seule : l'humain a interrompu la commande ou abandonné le prompt de `serfa answer` ; rien n'est envoyé ni écrit |

La colonne MCP dit où l'agent voit l'erreur : dans le résultat de l'outil, ou en réponse HTTP de `/mcp`. Un tiret : jamais par MCP.

**Ce qui n'est pas une erreur.** En mode `flag`, une réponse qui ne respecte pas le schéma est gardée : `201`, avec `valid: false` et ses écarts dans `errors`. Il n'y a donc pas de code `answer_invalid`.

**Un code inconnu** du client se traite par son statut HTTP, et par le code de sortie `1` dans la CLI. Un code ajouté entre dans cette table, dans `docs/cli.md` et dans le `match` de la CLI.

## Panics et arrêts

- **Un panic** dans un handler, un garde ou un cas d'usage répond `500 internal`, avec son `request_id`. Dans un outil MCP, le SDK fait tourner l'appel dans une tâche à part : l'appel reçoit alors une erreur d'outil `internal` (`isError`). Dans le flux `GET /questions/{id}/events`, le flux se ferme, comme à l'arrêt de serfa. Dans tous les cas, le message du panic ne part qu'au journal, sous le `request_id`, et serfa sert la requête suivante. Le binaire garde `panic = "unwind"` en release : c'est ce qui permet de rattraper un panic.
- **Le code ne panique pas de lui-même** : hors tests, `unwrap`, `expect`, `panic!`, l'indexation, le découpage de chaînes, l'arithmétique qui peut déborder et les `let _ =` sur un résultat sont refusés par clippy (`deny`). Une exception porte sa raison, à l'endroit même (`#[allow(…, reason = "…")]`). clippy ne voit ni `_ = x;` ni `.ok();` : la revue s'en charge. Une erreur du stockage qui ferme le flux `events` part au journal.
- **Ce qu'aucune couche ne rattrape** : un débordement de pile, un manque de mémoire, un `abort`. Le processus meurt, et `brew services` (`keep_alive`) le relance. Les limites des entrées (profondeur 64, tailles des corps) écartent les débordements que le contenu d'un client pourrait provoquer.

## Ce que serfa émet déjà

Tous les codes de la table, sauf ceux qu'apportent les PR suivantes de #11 et #17 :

- `rate_limited`, avec les quotas de #17.

Trois réponses du SDK MCP restent hors du contrat, sans `request_id`, parce que le SDK les rend au format JSON-RPC ou sans corps :
- des `arguments` d'outil qui ne sont pas un objet JSON (tableau, chaîne) : une erreur JSON-RPC `-32601` (« method not found », un code trompeur du SDK), dans le flux de la réponse ;
- en protocole `2026-07-28`, une requête dont le `_meta` manque ou est mal formé : un `400` au format JSON-RPC, code `-32602` ;
- un `DELETE` d'une session inconnue : `202`, sans corps.

## Choix tranchés par Baptou (5 novembre 2026)

| Sujet | Choix | Écarté, et pourquoi |
|---|---|---|
| Granularité des codes | un code par cause, chacun avec un seul statut HTTP ; la CLI les regroupe en 7 codes de sortie | un code par statut HTTP (`not_found`, `conflict`…) : il ne dirait rien de plus que le statut, et un client qui veut distinguer une page absente d'une question absente, ou un schéma refusé d'un JSON illisible, devrait lire le message, qui n'est pas un contrat |
| Base illisible au démarrage | mode dégradé : serfa démarre, toute requête répond `storage_unavailable`, et le journal donne le chemin, la cause et le remède | sortir avec un message : sous `brew services` (`keep_alive`), launchd le relancerait toutes les 10 secondes, et les clients verraient un serveur injoignable au lieu de la cause |
