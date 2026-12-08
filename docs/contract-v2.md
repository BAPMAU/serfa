# Contrat v2 de serfa

Ce que serfa promet à ses clients : un agent par MCP, une page ou un script par HTTP. Le serveur Rust (`server/`) suit le [contrat v3](contract-v3.md), qui reprend celui-ci et ajoute le dashboard ; le POC Go, retiré à la bascule (#13), suivait le [contrat v1](contract-v1.md).

Le v2 reprend le v1 et ajoute un **token par utilisateur** (#12) : seul le compte qui fait tourner serfa lit et écrit ses questions, ni les autres comptes de la machine, ni une page web. Ce qui change :

- toute requête porte le token, en `Authorization: Bearer` ; une page porte à la place la **clé de sa question**, en cookie ;
- la page s'ouvre par un **lien à clé**, que renvoie le dépôt de la page : le token ne quitte jamais son fichier ;
- plus aucun CORS, et une écriture n'est acceptée que de l'origine de serfa elle-même ;
- le `401` a déjà le format d'erreur de #11.

## Le parcours

```mermaid
sequenceDiagram
  participant A as Agent
  participant S as serfa
  participant P as Page (navigateur)
  A->>S: MCP create_question {id, schema} (Bearer)
  A->>S: PUT /questions/{id}/page (Bearer)
  S-->>A: 200 {"url": "…/questions/{id}/page?key=…"}
  A->>S: GET /questions/{id}/events (Bearer, Monitor)
  P->>S: GET /questions/{id}/page?key=…
  S-->>P: 200, cookie serfa_key, relais vers /questions/{id}/page
  P->>S: GET /questions/{id}/page, puis GET /questions/{id} (cookie)
  P->>S: POST /questions/{id}/answers {answer, comment} (cookie)
  S-->>P: 201 + la réponse (valid, errors)
  S-->>A: event: la réponse
  A->>S: MCP get_question {id} (Bearer)
```

## Le token

- Au premier démarrage, serfa crée le fichier `token` à côté de sa base, en 0600 : 32 octets aléatoires en hexadécimal (64 caractères). Avec les réglages par défaut, c'est `~/.serfa/token`, dans un dossier en 0700.
- Il le relit à chaque démarrage : le token est stable. Un fichier lisible par d'autres comptes est refermé en 0600. Un fichier qui ne contient pas 64 chiffres hexadécimaux empêche le démarrage ; le supprimer en fait créer un nouveau.
- Les agents et les scripts envoient `Authorization: Bearer <token>` (schéma insensible à la casse), sur `/mcp` comme sur `/questions…`.
- Le token ne passe jamais en argument d'une commande : sur macOS, un autre compte lit les lignes de commande avec `ps`. `curl` le reçoit par son entrée standard :

```sh
printf 'header = "Authorization: Bearer %s"\n' "$(cat ~/.serfa/token)" | curl -K - http://127.0.0.1:7777/questions
claude mcp add -s user --transport http serfa http://127.0.0.1:7777/mcp --header "Authorization: Bearer $(cat ~/.serfa/token)"
```

`claude mcp add` le prend en argument, le temps d'une commande qui ne dure pas : voir les points ouverts.

## La page

Le token ne quitte jamais son fichier : ni lien, ni cookie. Un lien finit dans la conversation de l'agent (et le contexte envoyé au fournisseur du modèle) et dans l'historique du navigateur. Un cookie part vers **tous les ports** de l'hôte, donc vers n'importe quel serveur sur `127.0.0.1`, y compris celui d'un autre compte. La page reçoit donc la **clé de sa question** : HMAC-SHA256 de l'id (décodé) sous le token, en hexadécimal.

1. `PUT /questions/{id}/page` dépose la page et répond `200 {"url": "http://<hôte>/questions/{id}/page?key=<clé>"}`. L'agent donne ce lien.
2. Sur `GET /questions/{id}/page?key=<clé>`, serfa vérifie la clé. Il répond `200` avec un cookie et une page relais :
   - `Set-Cookie: serfa_key=<clé>; HttpOnly; SameSite=Strict; Path=/questions/{id}` ;
   - `Referrer-Policy: no-referrer`, et un `<meta http-equiv="refresh">` vers `/questions/{id}/page`, sans la clé.

   Un relais plutôt qu'un `303` : après un lien cliqué sur un autre site, le navigateur traite la redirection comme une requête intersite et retient le cookie `Strict`. Le relais repart de l'origine de serfa et porte le cookie.
3. Quel que soit son contenu, la page appelle serfa depuis la même origine ; le cookie part avec chaque `fetch`.

La clé ouvre les routes dont une page a besoin, pour sa question : `GET /questions/{id}`, `GET /questions/{id}/page`, `GET /questions/{id}/events` et `POST /questions/{id}/answers`. Elle n'ouvre ni une autre question, ni `/mcp`, ni `GET /questions`, ni `PUT /questions/{id}/page`. Elle reste valable après un redémarrage, tant que le token ne change pas. Un lien avec une mauvaise clé, ou avec le token, reçoit un `401`.

**Les pages sont de confiance.** Elles partagent l'origine de serfa, et `Path` n'est pas une frontière : le script d'une page peut lire et répondre à toute question dont ce navigateur a ouvert la page. Mesuré le 4 novembre 2026 dans le navigateur cadencr. Seul le porteur du token dépose une page, et l'agent la compose librement, mais il l'écrit lui-même : il échappe tout texte venu d'ailleurs, et ne charge un script tiers qu'épinglé et vérifié par SRI. Une CSP `sandbox` isolerait les pages, mais elle leur retire aussi leur cookie (mesuré : `401` sur leur propre question).

## Modèle

Inchangé depuis le [v1](contract-v1.md#modèle) : question immuable (`id`, `schema`, `created_at`, `answers`), réponses ajoutées sans jamais être modifiées (`answer`, `comment`, `valid`, `errors`, `created_at`), mode `flag`.

## Outils MCP

Inchangés depuis le [v1](contract-v1.md#outils-mcp) : `create_question {id, schema}`, `get_question {id}`, `list_questions {}`, sur `POST /mcp`. Sans token valide, `/mcp` répond `401` avant toute session MCP.

## Routes HTTP

| Route | Accès | Corps | Succès | Erreurs |
|---|---|---|---|---|
| `GET /questions` | Bearer | | `200`, liste des questions | `401` |
| `GET /questions/{id}` | Bearer ou clé | | `200`, la question | `401`, `404` |
| `POST /questions/{id}/answers` | Bearer ou clé | `{"answer": <json>, "comment": "..."}` | `201`, la réponse stockée (avec `valid` et `errors`) | `400` corps illisible, `401`, `403` origine, `404`, `422` ni `answer` ni `comment` |
| `PUT /questions/{id}/page` | Bearer | HTML brut, 1 Mio au plus | `200`, `{"url": "…/page?key=<clé>"}` ; une page existante est remplacée | `400` page vide, `401`, `403` origine, `404`, `413` trop grosse |
| `GET /questions/{id}/page?key=<clé>` | la clé | | `200`, cookie `serfa_key` et relais | `401` |
| `GET /questions/{id}/page` | Bearer ou clé | | `200`, `text/html; charset=utf-8`, la page telle que déposée | `401`, `404` question inconnue ou sans page |
| `GET /questions/{id}/events` | Bearer ou clé | | `200`, `text/event-stream`, ouvert jusqu'à la déconnexion | `401`, `404` |

Toute route, une route inconnue comprise, répond `401` sans token valide. Le corps du `401` suit déjà le format de #11, avec l'en-tête `WWW-Authenticate: Bearer` :

```json
{"error": {"code": "unauthorized", "message": "missing or wrong token: send Authorization: Bearer <token>, …"}}
```

Les autres erreurs gardent le corps du v1, `{"error": "<message>"}`, jusqu'à #11.

**Prévue, hors v2 :** `POST /questions {id, schema}`, avec Bearer et les mêmes erreurs que `create_question`, pour la CLI (#3, milestone 3).

**Flux d'événements** : inchangé depuis le [v1](contract-v1.md#routes-http) (`id` = position de la réponse, `data` = la réponse sur une ligne, `?after=N`).

## Origines

- **Pas de CORS.** La page est servie par serfa, sur sa propre origine, et n'en a pas besoin ; les agents et les scripts n'envoient pas d'`Origin`. Aucune autre origine ne reçoit d'en-tête CORS, `null` (une page en `file://` ou une iframe sandboxée) et les autres ports loopback compris : le navigateur leur interdit de lire les réponses.
- **Les écritures** (toute méthode sauf `GET`, `HEAD` et `OPTIONS`) qui portent un `Origin` ne sont acceptées que s'il désigne serfa lui-même : `http://` ou `https://` suivi du même `hôte:port` que l'en-tête `Host`. Sinon, `403`. Pour le navigateur, `127.0.0.1:9999` et `127.0.0.1:7777` sont le même site : une page servie sur un autre port enverrait la clé avec son `POST`.
- **Le `Host`** doit être loopback (`localhost`, `127.0.0.1`, `[::1]`), sinon `403` : ce qui bloque le DNS rebinding.

Une page ouverte hors de serfa (`file://`, autre serveur local) ne peut donc plus appeler serfa.

## Choix figés (4 novembre 2026)

| Sujet | Choix | Écarté |
|---|---|---|
| Ce que porte le cookie de la page | une clé par question, HMAC-SHA256 de l'id sous le token, `Path=/questions/{id}`, limitée aux routes de la page | le token lui-même (envoyé à tout serveur sur `127.0.0.1`, il donnerait tout, `/mcp` compris) ; une clé unique pour toutes les pages (une fuite ouvrirait toutes les questions) |
| Ce que porte le lien de la page | la clé, rendue par `PUT /questions/{id}/page` | le token (dans la conversation et l'historique, il ouvrirait tout) ; une clé calculée par l'agent (`openssl -hmac` met le token sur la ligne de commande) ; un code à usage unique (un état à tenir, pour un gain limité : la clé ne vaut que pour une question) |
| Isolation des pages | les pages sont de confiance, composées librement par l'agent, avec pour seuls garde-fous l'échappement et le SRI | une CSP `sandbox` avec la clé injectée dans la page (le contrat des pages change, et toutes les pages sont à réécrire) ; une origine par question sur `*.localhost` (résolution incertaine sous Safari) |
| Origines acceptées | l'origine de serfa seule, sans CORS | le CORS loopback avec Bearer seul (aucun usage connu, le token fuirait avec la page) ; la liste v1 sans `null` (réponse forgée depuis un autre port) |
| Où vit le token | à côté de la base (`-data`), `~/.serfa/token` par défaut | un chemin fixe, qui ne suivrait pas `-data` |

## Points ouverts

Ceux du [v1](contract-v1.md#points-ouverts-pour-la-milestone-2), plus :

- `claude mcp add --header` met le token sur la ligne de commande, le temps de la commande, puis dans `~/.claude.json` (0600).
- Le lien et le cookie portent la clé d'une question : qui les lit peut lire cette question et y répondre. Un code à usage unique sortirait la clé de la conversation.
- La table des codes d'erreur et le format `{"error": {"code", …}}` pour toutes les autres erreurs : #11.
