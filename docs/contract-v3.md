# Contrat v3 de serfa

Ce que serfa promet à ses clients : un agent par MCP, une page, le dashboard ou un script par HTTP. Le serveur Rust (`server/`) le respecte.

Le v3 reprend le [contrat v2](contract-v2.md) et ajoute le **dashboard** (#33, conçu par le spike #4 dans [`dashboard.md`](dashboard.md)) : une page servie à `/` qui liste toutes les questions et mène chacune à sa page. Ce qui change :

- `GET /` sert le dashboard, sans token ni clé ;
- une **clé du dashboard** ouvre `GET /questions`, et rien d'autre ;
- `GET /questions` et `list_questions` rendent la plus récente en tête, et `GET /questions` donne à chaque question son `page_url`.
- `GET /proof` permet à un client de vérifier son serveur avant de lui envoyer le token (#17).

Le token, la clé et le lien d'une page, et les origines sont ceux du v2. La CLI ([`cli.md`](cli.md)) y ajoute `POST /questions`, qui crée une question comme l'outil MCP `create_question`, et deux routes d'administration, `GET /admin/dump` et `POST /admin/restore`, pour `serfa dump` et `serfa restore`.

## Le dashboard

```mermaid
sequenceDiagram
  participant T as Terminal
  participant N as Navigateur
  participant S as serfa
  T-->>N: http://127.0.0.1:7777/#key=<clé du dashboard> (serfa dashboard, #34)
  N->>S: GET / (le fragment reste dans le navigateur)
  S-->>N: 200, la page, sans aucune donnée
  N->>N: clé rangée en localStorage, fragment effacé de l'adresse
  N->>S: GET /questions (Authorization: Bearer <clé du dashboard>)
  S-->>N: 200, la plus récente en tête, chacune avec page_url
  N->>S: clic sur une ligne : GET /questions/{id}/page?key=… (v2)
```

- **La page** est du HTML embarqué dans le binaire. Elle ne porte aucune donnée : avec `GET /proof`, c'est la seule route ouverte sans token ni clé. Le `Host` reste vérifié (`403` hors loopback).
- **La clé du dashboard** : HMAC-SHA256 du message vide sous le token, en hexadécimal, soit la clé de l'id vide. Aucune question n'a l'id vide (le cœur le refuse), donc aucune clé de page ne lui est égale. Elle reste valable après un redémarrage, tant que le token ne change pas.
- **Le lien** : `http://<hôte>/#key=<clé>`. Le fragment ne part jamais vers le serveur ni dans un `Referer`. La page range la clé dans le `localStorage` de son origine, port compris, puis efface le fragment. Un lien collé dans un onglet déjà ouvert sur `/` recharge la page.
- **L'envoi** : `Authorization: Bearer <clé du dashboard>`, sur `GET /questions` seulement (query string comprise). En elle-même, elle n'ouvre ni une question seule, ni une page, ni ses événements, ni `/mcp`, ni `PUT …/page`, et elle ne vaut rien en cookie. Rien ne part automatiquement : le dashboard n'ouvre aucune surface CSRF.
- **Ce qu'elle donne** : `GET /questions` rend le `page_url` de chaque question, donc la clé de chaque question qui a une page. Le lien de page pose le cookie qui ouvre `POST …/answers`. Qui détient la clé du dashboard lit donc toutes les questions et peut répondre à toutes celles qui ont une page. Il ne peut ni créer une question, ni déposer une page, ni passer par `/mcp`.
- **Un `401`** efface la clé rangée, et la page demande le lien de `serfa dashboard`.
- **Contenu non fiable** (#17) : l'id, le titre et tout ce que porte une question viennent de clients non fiables. Le dashboard les écrit par `textContent`, jamais en HTML.
- **Ce qu'elle étend : ce qu'une page lit.** Le script d'une page de question est servi sur la même origine. Il lit donc `serfa_dashboard_key` dans le `localStorage`, et par `GET /questions` les clés de toutes les questions. En v2, une page n'atteignait que les questions dont ce navigateur avait déjà ouvert la page, par leurs cookies `HttpOnly` qu'elle ne lit pas mais que le navigateur joint. Une fois le dashboard ouvert dans ce navigateur, une page atteint toutes les questions. Le choix reste celui du v2 : les pages sont de confiance, écrites par le porteur du token, qui échappe tout texte venu d'ailleurs et épingle ses scripts tiers par SRI.

## Modèle de menace (#17)

serfa tourne en local, sur un Mac qui peut avoir plusieurs comptes, et reçoit des réponses de n'importe qui. Aucun site web, aucun autre compte et aucun contenu ne doit pouvoir lire les données du compte, écrire à sa place, ni tromper l'agent qui les lit.

**De confiance** :
- le compte qui fait tourner serfa, et tout ce qui tient son token : ses agents par MCP, ses scripts, la CLI. Un agent est de confiance pour ce qu'il fait du token, pas pour ce qu'il écrit : un texte qu'il a lu peut l'avoir piégé, et ses `title` et `description` sont du contenu comme un autre (plus bas) ;
- les pages que le porteur du token dépose : elles partagent l'origine de serfa (v2). L'agent qui les écrit y échappe tout texte venu d'ailleurs ;
- le navigateur de ce compte, qui garde la clé du dashboard et les cookies des pages. Le lien du dashboard ne se donne pas : il lit toutes les questions.

**Pas de confiance** :
- **les autres comptes de la machine** : ils joignent le loopback, lisent les lignes de commande (`ps`), lisent tout fichier ouvert aux autres, et peuvent écouter un port libre ;
- **tout site web** ouvert dans le navigateur : il envoie des requêtes à `127.0.0.1` (formulaires, `fetch` sans CORS, DNS rebinding) ;
- **qui tient le lien d'une page** : il lit cette question et y répond. Une réponse n'est pas forcément écrite par un humain ;
- **le contenu** : les réponses et les commentaires, mais aussi l'id, le `title` et la `description` d'un schéma. Tout ce qui l'affiche à un humain l'échappe : le dashboard et les pages du skill par `textContent`, la CLI par `\u{…}` ([`cli.md`](cli.md#contenu-non-fiable-17)), le journal par l'échappement de ses chemins.

**Hors du modèle** : l'administrateur de la machine ; un programme qui tourne sous le même compte, qui lit le token comme serfa ; le fournisseur du modèle, qui voit ce que voit l'agent.

### L'inventaire de #17

| Ligne | Traitement | Test |
|---|---|---|
| `Host` vérifié sur toutes les routes | `403` hors loopback, `/` et `/mcp` compris (v2) | `go_poc_defects`, `loopback_only` |
| CSRF des écritures | token ou clé de page ; un `Origin`, s'il est présent, doit être celui de serfa, `null` compris (v2). La CLI et les scripts n'en envoient pas | `go_poc_defects` |
| CORS | aucun en-tête CORS, pour aucune origine (v2) | `no_cors`, `go_poc_defects` |
| Local Network Access de Chrome | quand l'utilisateur laisse une page publique joindre le loopback, ses requêtes arrivent comme celles de tout site : sans token, avec une `Origin` étrangère, donc `401` ou `403`, et sans CORS, rien de lisible | `go_poc_defects`, `no_cors` |
| Fichiers en 0600, dossier en 0700 | [Le stockage](#le-stockage-11-17) | `go_poc_defects`, `storage` |
| Authentification sur le loopback | le token par compte (v2, #12) | `go_poc_defects`, `token` |
| XSS du dashboard | `textContent`, jamais de HTML (#33) | `dashboard` |
| Séquences ANSI et OSC dans la CLI | échappées, en texte comme en `--json` ([`cli.md`](cli.md#contenu-non-fiable-17)) | `untrusted_content_is_escaped`, `cli::text` |
| `title` et `description` du schéma | du contenu comme un autre : échappés partout où un humain les lit | `untrusted_content_is_escaped`, `dashboard` |
| `$ref` et `$schema` sans fichier ni réseau | [Les schémas](#les-schémas-11) | `go_poc_defects`, `schema_validation` |
| Messages sans état du système de fichiers | un fichier existant, absent, illisible, qui n'est pas du JSON ou un dossier : le même refus | `go_poc_defects` |
| Fichiers de travail du skill dans `/tmp/serfa` | un dossier par question, créé par `mktemp -d` pour le seul compte (0700, #57) | |
| Repli du skill sans serfa, page servie sur le loopback | retiré : sans serfa, l'agent pose la question dans le chat (#72) | `the_skill_never_serves_a_page_itself` |
| Préfixe Homebrew réservé au premier compte | écarté : c'est le modèle de Homebrew, et les données de serfa n'y vivent pas (`~/.serfa`). Un second compte qui lance le binaire d'un autre lui fait confiance, comme pour tout outil de Homebrew | |
| Port squatté par un autre compte, `[::1]` compris | le client vérifie le serveur avant d'envoyer le token ([La preuve du serveur](#la-preuve-du-serveur-17)) ; le skill ne l'envoie que par la CLI, ou par un `curl` juste après `serfa list` (#68) ; reste exposé un lien ouvert dans le navigateur pendant le squat | `proof`, `a_squatter_never_gets_the_token` |
| Journal `var/log/serfa.log` lisible par tous | refermé en 0600 au démarrage ; passé 10 Mio, copié dans `serfa.log.1` (0600) puis vidé ([Le processus](#le-processus-11)) | `the_log_is_private_and_bounded` |
| Provenance d'une réponse, visible par l'agent | justificatif vérifié lors de l'écriture, voir le [contrat v4](contract-v4.md#provenance-des-réponses-17) | `answer_provenance_comes_from_the_verified_credential` |
| Quotas et limite de débit | à décider (points ouverts) | |

Les tests sont dans `server/tests/contract.rs`, sauf `untrusted_content_is_escaped` et `a_squatter_never_gets_the_token`, dans `server/tests/cli.rs`, `the_skill_never_serves_a_page_itself`, dans `server/tests/skill.rs`, et `cli::text`, dans `server/src/cli/text.rs`. Les quatre défauts du POC Go (DNS rebinding, CSRF suivi d'une injection de prompt, un schéma qui lit les fichiers, un store lisible par les autres comptes et ouvert sans authentification) sont rejoués tels quels par `go_poc_defects`.

## La preuve du serveur (#17)

Un autre compte du Mac peut écouter `127.0.0.1:7777` pendant que serfa est arrêté, par exemple à l'ouverture de sa session, avant celle du compte de serfa. Un client qui lui enverrait le token lui ouvrirait tout. Avant de l'envoyer, le client demande donc au serveur de prouver qu'il le tient :

1. Le client tire 32 octets au hasard, en hexadécimal : le défi.
2. `GET /proof?challenge=<défi>`, sans token. serfa répond `200 {"proof": "<preuve>"}`, où la preuve est HMAC-SHA256 du défi, d'une espace et de l'adresse locale de la connexion (`<défi> 127.0.0.1:7777`), sous la clé `serfa-proof:` suivie du token, en hexadécimal.
3. Le client calcule la même preuve depuis son fichier `token` et l'adresse qu'il a jointe. Si elle est égale, il envoie ses requêtes avec le token, toutes vers cette adresse : `localhost` en désigne deux, `127.0.0.1` et `[::1]`, et la CLI s'en tient à celle qui a prouvé. Sinon, il s'arrête sans avoir envoyé le token, et sans montrer ce que le serveur a dit.

- **Pourquoi l'adresse** : sans elle, la preuve se relaierait. Un squatteur sur `[::1]:7777`, pendant que serfa écoute `127.0.0.1:7777`, passerait le défi à serfa et rendrait sa preuve à un client qui dit `localhost`. Avec elle, serfa prouve pour `127.0.0.1:7777`, et le client, qui a joint `[::1]:7777`, refuse. Il en va de même pour un relais sur un autre port.
- **Ce que la preuve ne livre pas** : rien sur le token, puisque le défi change à chaque fois. Ni la clé d'une question, qui est un HMAC sous le token lui-même et non sous `serfa-proof:` suivi du token : aucun défi ne donne la clé d'un id, même ancien.
- **Qui vérifie** : la CLI, avant chaque commande, `serfa dashboard` comprise ([`cli.md`](cli.md)). L'agent passe par `serfa mcp-headers`, le `headersHelper` de Claude Code, lancé à chaque connexion MCP : il vérifie, puis donne l'en-tête `Authorization`. Le MCP se branche par `claude mcp add-json -s user serfa "{\"type\":\"http\",\"url\":\"http://127.0.0.1:7777/mcp\",\"headersHelper\":\"$(brew --prefix)/opt/serfa/bin/serfa mcp-headers\"}"`, et le token ne passe plus en argument de commande ni dans `~/.claude.json`. Un script qui appelle `curl` vérifie d'abord par une commande serfa (`serfa list > /dev/null`).
- **Un serveur sans preuve** : un serfa plus ancien que la CLI répond `401` à `/proof`, comme à toute route inconnue sans token ; il ne se distingue pas d'un squatteur, et la CLI conseille `brew services restart serfa`. Un serfa dégradé répond `503` sans preuve : la CLI sort aussi en `7`, en disant que, si c'est serfa, son journal dit pourquoi.
- **Une IP, jamais `localhost`**, pour ce que serfa ne joint pas lui-même. `localhost` désigne `127.0.0.1` et `[::1]`, et serfa n'écoute que sur la première : un autre compte peut tenir l'autre pendant que serfa tourne. La CLI s'en tient à l'adresse qui a prouvé, mais Claude Code et le navigateur résolvent `localhost` à chaque connexion. `serfa mcp-headers` refuse donc une URL MCP en `localhost`, et `serfa dashboard` une adresse en `localhost` (code `2`), en demandant `127.0.0.1`.
- **Ce qui reste exposé** :
  - un navigateur qui ouvre un lien de serfa pendant qu'un squatteur tient le port lui donne ce que l'origine garde, la clé du dashboard et les cookies des pages. Un lien de page écrit avec `localhost` (`serfa show`, `serfa ask` lancés avec `--addr localhost:…`) peut y mener même pendant que serfa tourne ;
  - l'en-tête MCP vit toute une session : Claude Code lance `serfa mcp-headers` à la connexion, puis le garde. Avec une URL en IP, un squatteur ne prend le port que si serfa s'arrête pendant la session ; la requête MCP suivante lui porte alors le token ;
  - un MCP branché par `--header`, comme avant #17, marche toujours, mais sans vérification : le rebrancher par `claude mcp add-json` (README). Un client MCP autre que Claude Code, sans `headersHelper`, envoie aussi son en-tête sans vérifier.

## Modèle

Celui du [v1](contract-v1.md#modèle). `GET /questions` ajoute à chaque question :

| Champ | Type | Sens |
|---|---|---|
| `page_url` | chaîne ou `null` | le lien à clé de sa page, le même que celui que renvoie `PUT /questions/{id}/page` ; `null` sans page |

`page_url` n'apparaît que dans `GET /questions` : ni `GET /questions/{id}`, ni les outils MCP ne le portent.

### Les entrées (#11)

- **L'id** d'une nouvelle question : 1 à 128 caractères parmi les lettres ASCII, les chiffres, `.`, `_` et `-`, sans être `.` ni `..`. Il passe tel quel dans une URL, sans encodage, et aucun caractère Unicode ne s'y fait passer pour un autre (restent les confusions de l'ASCII, `l` et `1`, `O` et `0`). Les questions créées avant cette règle gardent leur id.
- **Le corps d'une réponse** est un objet JSON qui ne porte que `answer` et `comment`, tous deux facultatifs, 1 Mio au plus. `answer: null` vaut absent. Un champ inconnu (`anwser`), un champ en double (à n'importe quelle profondeur de `answer` : serfa la garde telle qu'envoyée et la valide telle que lue, les deux doivent dire la même chose), du contenu après l'objet, de l'UTF-8 invalide ou un surrogate isolé (`"\ud800"`) sont refusés.
- **Le commentaire** : une chaîne (`null` est refusé) de 64 Kio au plus, sans caractère de contrôle ASCII (U+0000 à U+001F, et DEL) sauf la tabulation et les sauts de ligne (`\n`, `\r`). Un `\r` seul réécrirait une ligne dans un terminal : la CLI l'échappera, comme tout contrôle C0 hors `\n` (`cli.md`, #17), et le journal de serfa écrit tout texte échappé. Les contrôles C1 et bidirectionnels passent aussi : la CLI les échappera à l'affichage.

- **La profondeur** : `answer` et `schema` imbriquent au plus 64 tableaux ou objets (`serfa_core::MAX_JSON_DEPTH`), par HTTP comme par MCP. Un client qui lit `GET /questions` en ajoute quelques-uns autour, et beaucoup de parseurs s'arrêtent à 128 : la moitié laisse de la marge.

Chaque refus est un `request_invalid`, dont `details` désigne le champ par un JSON Pointer (`/id`, `/comment`, `/anwser`, `/answer`, `/schema`), sauf quand le corps entier est illisible ; un corps trop gros est un `payload_too_large`, et serfa ferme la connexion après sa réponse.

### Les schémas (#11)

- **`format` est toujours vérifié** (email, date, date-time, uri, uuid, ipv4…), quel que soit le draft, alors que 2019-09 et 2020-12 en font une simple annotation : un agent qui écrit `format: email` attend une vérification. Un format que le validateur ne connaît pas est ignoré.
- **Les mots-clés inconnus sont refusés** en 2020-12 (Baptou) : une faute de frappe (`properites`, `requird`, `minSize`), à n'importe quelle profondeur, refuse la question en `schema_invalid`, et `details` donne son chemin (`/schema/properties/b/minSize`). Les annotations standards passent (`title`, `description`, `default`, `examples`, `$comment`, `deprecated`…), ainsi que toute clé en `x-`, laissée à l'agent. `false`, qu'aucune réponse ne respecte, est refusé. Un schéma qui déclare un autre `$schema` (draft-07, 2019-09) n'est contrôlé que par son propre méta-schéma : ses fautes de frappe passent encore.
- **Les erreurs d'un schéma** gardent leur chemin dans `details`, une faute de valeur comme un mot-clé inconnu (`/schema/properties/a/type` pour `"type": "strng"`). Un refus, comme un verdict, en liste 100 au plus.
- **Le coût d'un schéma est borné** : vérifier une valeur ne peut pas parcourir plus de 100 000 sous-schémas, chaque référence remplacée par sa cible (`$ref`, `$dynamicRef`, `$recursiveRef`, qu'elles visent un pointeur, une `$anchor`, une `$dynamicAnchor` ou un `$id`). Le coût est compté avant que le validateur ne compile le schéma : sa compilation d'un schéma coûteux prendrait des gigaoctets. Une référence qui ne vise rien dans le schéma est refusée (« names nothing in the schema »), sauf vers un méta-schéma embarqué, de coût fixe. Le parcours s'arrête à 512 niveaux d'imbrication, références suivies comprises, ce qui borne aussi sa pile : un objet imbriqué compte pour plusieurs niveaux, et une chaîne d'une centaine de `$ref` simples est déjà refusée comme trop coûteuse. La borne n'a pas de chemin de contournement. Une cible appelée deux fois au même endroit compte deux fois : une chaîne de `allOf: [{$ref: x}, {$ref: x}]` double à chaque maillon, et la question est refusée en `schema_invalid` (« too costly to check »). Un cycle compte une fois, puisque sa récursion suit la valeur, bornée par la profondeur.
- **Le draft** suit le `$schema` du schéma (2020-12 s'écrit en `http` ou `https`, avec ou sans `#`) ; sans `$schema`, c'est 2020-12, fixé par serfa plutôt que laissé au défaut du crate : une mise à jour du validateur ne change pas le sens d'une question.
- **Le verdict d'une réponse** est calculé à son arrivée et gardé tel quel. Une réponse plus tardive est jugée par le validateur du serfa qui tourne alors : une mise à jour du crate peut juger autrement un `format` ou un `pattern` limite, jamais une réponse déjà reçue. Une question créée par un serfa plus ancien, dont le schéma ne compile plus (un `$ref` vers un fichier) ou dépasse le coût borné, garde ses réponses : chacune est enregistrée en `valid: false`, avec « not checked » et la raison, jamais un `500`.
- **Les `$ref` et `$schema`** ne se résolvent que dans le schéma lui-même, ou vers les méta-schémas de JSON Schema embarqués dans le binaire (`https://json-schema.org/draft/2020-12/schema` et ceux des autres drafts) : aucun fichier, aucun réseau (ADR 0001).
- **Les `pattern`** suivent ECMA-262 (lookahead compris), par `fancy-regex`, dont le retour arrière est borné à un million de pas, pour chaque `pattern` et chaque valeur. Une valeur qui atteint la borne est comptée comme ne correspondant pas : `valid: false`, avec « pattern too costly to check on this value ». La borne ne vaut pas pour toute la réponse : beaucoup de chaînes longues sous des `pattern` coûteux peuvent prendre quelques secondes, dans la limite d'un corps de 1 Mio.
- **Les nombres** sont exacts jusqu'à 2^64 pour les entiers, et `multipleOf` décimal est juste (`0.07` est un multiple de `0.01`). Au-delà de 2^64, les entiers sont comparés en flottant.

### Le stockage (#11, #17)

- **Les fichiers** de la base (`serfa.db`, `-wal`, `-shm`, `.lock`) et le token sont créés en 0600, sans passer par 0644. Un fichier trouvé lisible par d'autres comptes est refermé en 0600 au démarrage. Le dossier est en 0700 quand serfa le crée ; un dossier qui existe déjà (un `-data` choisi à la main) garde ses droits, puisque d'autres fichiers peuvent y vivre : seuls ceux de serfa sont refermés.
- **Aucun lien symbolique n'est suivi** à la place d'un de ces fichiers : serfa agirait sur sa cible (ses droits refermés, une base créée ailleurs), et deux liens vers une base auraient chacun leur verrou. serfa démarre dégradé, et son journal dit de viser le vrai fichier.
- **Un seul serfa par base** : `serfa.db.lock`, à côté de la base, est verrouillé tant que serfa tourne. Le verrou porte sur un nom : une base qui a plusieurs noms (liens physiques) est refusée, car un serfa sur chaque nom écrirait chacun dans son `-wal`.
- **Une base ou un token que serfa ne peut pas servir** ne l'arrêtent pas : base tenue par un autre serfa ou verrouillée par un autre programme, qui n'est pas une base, endommagée, une base SQLite sans les tables de serfa, faite par un serfa plus récent, droits ou dossier qui manquent, lien symbolique, token illisible ou invalide. serfa vérifie une base par une connexion en lecture seule avant d'y écrire quoi que ce soit : une base refusée ressort telle qu'elle était, son `-wal` compris. serfa démarre en mode dégradé : toute requête qui passe le garde loopback répond `503 storage_unavailable`, `/mcp` compris. Son journal dit le chemin, la cause et le remède. Un serfa dégradé le reste jusqu'à son redémarrage (`brew services restart serfa`), une fois la cause corrigée.
- **La version du schéma SQL** est dans `PRAGMA user_version` (1 aujourd'hui). Une base plus ancienne est mise à jour en une transaction : une migration coupée laisse la base telle qu'elle était.
- **La durabilité** : `synchronous=FULL`, `fullfsync` et `checkpoint_fullfsync`, pour qu'une réponse acceptée survive à une coupure de courant sous macOS. Une écriture attend une base occupée 5 secondes, puis répond `storage_unavailable`.

### Le processus (#11)

- **Sans `HOME`** (launchd, une tâche cron), la base par défaut serait un chemin relatif au dossier courant : serfa refuse de démarrer (code `2`) et demande `--data PATH`.
- **Un port déjà pris**, ou une adresse invalide : serfa sort en `2`, avec l'adresse et la cause, sans avoir créé ni base ni token : il écoute avant d'ouvrir sa base. Sous `brew services`, launchd réessaie, et serfa démarre quand le port se libère.
- **L'arrêt** (`SIGTERM` de `brew services stop`, ou `Ctrl-C`) est propre. serfa n'accepte plus de connexion et ferme les flux `events`. Les requêtes en cours, les appels MCP compris, finissent et reçoivent leur réponse. Ce qui reste ouvert, une session MCP qu'un client tient, ou une requête plus longue, a 5 secondes ; puis serfa sort, en `0`. Une écriture interrompue est annulée par SQLite, jamais à moitié faite.
- **Aucun délai** sur les requêtes, ni global ni par route : un flux `events` reste ouvert aussi longtemps qu'on le lit, et les autres routes sont bornées par leurs limites d'entrée (taille, profondeur, coût). Un délai par route reste à décider, consigné sur #11.
- **Le journal** (la sortie d'erreur, `var/log/serfa.log` sous `brew services`) porte une ligne par réponse 4xx ou 5xx : `<request_id> <statut> <code> <méthode> "<chemin>"`. Le chemin y figure sans sa requête, donc jamais une clé de page, et il est échappé : une requête ne peut pas forger une ligne. Une erreur d'outil MCP, rendue dans une réponse `200`, a sa ligne aussi : `<request_id> <statut> <code> tool error`. La cause d'une erreur interne suit sous le même `request_id`. Restent hors du journal les erreurs JSON-RPC que le SDK rend en `200` (méthode inconnue, `arguments` qui ne sont pas un objet). Quand ce journal est un fichier, serfa le referme en 0600 au démarrage : launchd le crée lisible par tous les comptes, et il porte des ids de question et les causes des erreurs internes. Passé 10 Mio (`serfa::log::MAX_LOG`), serfa en copie le contenu dans `serfa.log.1`, à côté du fichier réel (0600), puis le vide et y écrit une ligne qui le dit. Le disque est borné à 20 Mio et une ligne, même quand un autre compte multiplie les requêtes refusées, et l'erreur récente qu'on cherche par son `request_id` reste dans l'une des deux copies (Baptou, #17, 16 novembre 2026). Le message d'un panic passe aussi par le journal. Si serfa ne peut pas vider le journal, il le dit une fois et cesse d'essayer. Les droits ne retirent rien à un compte qui avait déjà ouvert le fichier avant qu'il soit refermé : il le lit tant qu'il le garde ouvert, rotations comprises.

## Outils MCP

Ceux du [v1](contract-v1.md#outils-mcp), avec le token du v2. `list_questions` rend la plus récente en tête. `create_question` suit la règle d'id et de profondeur des entrées. Un membre en double, n'importe où dans le message JSON-RPC, est refusé avant le SDK, qui garderait le dernier : `400 request_invalid`, avec son chemin dans le message JSON-RPC, donné par `details` (`/params/arguments/schema/type`). Une session MCP inactive pendant 5 minutes est fermée (`mcp::SESSION_IDLE`) : la requête suivante reçoit `404` (`session_not_found`), et le client en ouvre une autre.

## Routes HTTP

| Route | Accès | Corps | Succès | Erreurs |
|---|---|---|---|---|
| `GET /` | aucun | | `200`, `text/html; charset=utf-8`, la page du dashboard | `403` hôte |
| `GET /proof?challenge=<64 hex>` | aucun | | `200`, `{"proof": "<hex>"}` | `400` défi absent ou mal formé, `403` hôte |
| `GET /questions` | Bearer, ou la clé du dashboard | | `200`, toutes les questions, la plus récente en tête, chacune avec `page_url` | `401` |
| `GET /questions/{id}` | Bearer ou clé | | `200`, la question | `401`, `404` |
| `POST /questions` | Bearer | `{"id": "...", "schema": <json>}`, rien d'autre | `201`, la question créée | `400` corps illisible, id refusé, champ absent, inconnu ou en double, membre en double à toute profondeur du schéma ; `401`, `403` origine, `409` id pris, `413` plus de 1 Mio, `422` schéma refusé |
| `POST /questions/{id}/answers` | Bearer ou clé | `{"answer": <json>, "comment": "..."}` | `201`, la réponse stockée (avec `valid` et `errors`) | `400` corps illisible, champ inconnu, commentaire refusé ; `401`, `403` origine, `404`, `413` plus de 1 Mio, `422` ni `answer` ni `comment` |
| `PUT /questions/{id}/page` | Bearer | HTML brut, 1 Mio au plus | `200`, `{"url": "…/page?key=<clé>"}` ; une page existante est remplacée | `400` page vide, ou dont le `<body>` lu comme un navigateur ne contient ni élément ni texte, `401`, `403` origine, `404`, `413` trop grosse |
| `GET /questions/{id}/page?key=<clé>` | la clé | | `200`, cookie `serfa_key` et relais | `401` |
| `GET /questions/{id}/page` | Bearer ou clé | | `200`, `text/html; charset=utf-8`, la page telle que déposée | `401`, `404` question inconnue ou sans page |
| `GET /questions/{id}/events` | Bearer ou clé | | `200`, `text/event-stream`, ouvert jusqu'à la déconnexion | `401`, `404` |
| `GET /admin/dump` | Bearer | | `200`, `application/vnd.sqlite3`, une copie cohérente de toute la base (`VACUUM INTO`) | `401` |
| `POST /admin/restore` | Bearer | une copie faite par `GET /admin/dump`, 1 Gio au plus | `200`, `{"questions", "answers", "pages", "backup"}` : la base est remplacée, l'ancienne gardée dans `backup` (0600), les flux `events` ouverts fermés | `400` corps vide, pas une base serfa saine, schéma plus récent ; `401`, `403` origine, `413` |

Il n'y a pas de CORS : un preflight `OPTIONS` ne porte pas de token, il reçoit donc `401`, et le navigateur n'envoie pas la requête. « Clé » désigne la clé d'une question (v2) ; la clé du dashboard n'ouvre que `GET /questions`. Toute autre route, une route inconnue comprise, répond `401` sans token valide, avec l'en-tête `WWW-Authenticate: Bearer`.

**L'ordre** est celui de l'insertion, inversé (le `rowid` implicite de SQLite) : la dernière question créée vient en tête, même à `created_at` égaux. Un `VACUUM` peut renuméroter ce `rowid` implicite, et donc changer cet ordre : voir les points ouverts.

**Les erreurs** suivent toutes le [contrat d'erreur](errors.md), sauf les exceptions qu'il liste : `{"error": {"code", "message", "request_id", "details"}}`, et un `code` par cause, avec son statut HTTP et son code de sortie de la CLI.

## Choix figés

Ceux du v2, plus ceux du dashboard, tranchés par Baptou le 4 novembre 2026 (détail dans [`dashboard.md`](dashboard.md#choix-tranchés-par-baptou-4-novembre-2026)) :

| Sujet | Choix | Écarté |
|---|---|---|
| Authentification du dashboard | une clé propre, dans le fragment du lien, gardée en `localStorage` et envoyée en `Authorization` | un cookie (il part vers tous les ports, donc vers le serveur d'un autre compte) ; un code à usage unique (un état côté serveur pour un gain faible) |
| Forme de `GET /questions` | les questions complètes, comme avant, triées et avec `page_url` ; la page calcule état et nombre de réponses | une vue résumé côté serveur (une seconde forme à tenir) |
| Port squatté (#17, 16 novembre 2026) | le serveur prouve qu'il tient le token (`GET /proof`), vérifié par la CLI avant chaque commande et par `serfa mcp-headers` pour Claude Code | la preuve pour la CLI seule (l'agent, qui tient le token sur `/mcp`, l'enverrait encore à un squatteur) ; documenter le risque sans code (aucun client protégé) |
| Journal (#17, 16 novembre 2026) | refermé en 0600 au démarrage ; passé 10 Mio, copié dans `serfa.log.1` puis vidé : 20 Mio au plus | vidé sans copie (l'erreur qu'on vient de voir peut disparaître) ; un journal tenu par serfa dans `~/.serfa` (il change de place pour `brew services`, et le plus de code) ; les droits seuls (un autre compte remplit le disque à coups de `401`) |
| Mots-clés inconnus (#11, 15 novembre 2026) | refusés en 2020-12, avec leur chemin ; `x-` laissé à l'agent ; `false` refusé | suivre la norme, qui les ignore : une faute de frappe désactive la règle sans rien dire, et chaque réponse sort en `valid: true` |
| `format` (#11, 6 novembre 2026) | toujours vérifié, quel que soit le draft | suivre la norme, où `format` n'est qu'une annotation en 2019-09 et 2020-12 : un agent qui écrit `format: email` recevrait `valid: true` pour `"bob"` |
| Règle d'id (#11, 5 novembre 2026) | ASCII strict : lettres, chiffres, `.`, `_`, `-`, 128 au plus, ni `.` ni `..` | un id Unicode normalisé en NFC : une dépendance de normalisation, des ids à encoder dans chaque URL, et des homoglyphes (un « а » cyrillique et un « a » latin, deux questions qui s'affichent pareil) |

## Points ouverts

Ceux du [v2](contract-v2.md#points-ouverts), sauf le token que `claude mcp add --header` mettait sur la ligne de commande : `serfa mcp-headers` le donne à Claude Code sans argument ([La preuve du serveur](#la-preuve-du-serveur-17)). Plus :

- La pagination par curseur de `GET /questions` (#11) : le dashboard suivra le curseur jusqu'au bout, comme `serfa list`.
- L'ordre repose sur le `rowid` implicite, qu'un `VACUUM` peut renuméroter (le `dump` de `cli.md` passe par `VACUUM INTO`). Le curseur de #11 devra reposer sur une colonne explicite (`INTEGER PRIMARY KEY` ou séquence), qui garderait aussi cet ordre.
- Le corps de `GET /questions` grossit avec la base, puisque serfa ne purge rien : on mesurera avant d'ajouter une vue résumé.
- **Les quotas et la limite de débit** (#17) : rien ne borne le nombre de réponses par question, le total, ni la taille de la base ; `rate_limited` est réservé dans le [contrat d'erreur](errors.md).
