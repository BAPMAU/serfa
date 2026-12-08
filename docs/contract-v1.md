# Contrat v1 de serfa

Ce que serfa promet à ses clients : un agent par MCP, une page ou un script par HTTP. Le POC Go le respectait jusqu'à sa retraite (#13) ; le serveur Rust suit le [contrat v2](contract-v2.md), qui renvoie ici pour ce qui n'a pas changé. Validé de bout en bout par le skill [`skills/serfa`](../skills/serfa/SKILL.md) le 3 novembre 2026.

## Le parcours

```mermaid
sequenceDiagram
  participant A as Agent
  participant S as serfa
  participant P as Page (navigateur)
  A->>S: MCP create_question {id, schema}
  A->>S: PUT /questions/{id}/page (HTML)
  A->>S: GET /questions/{id}/events (Monitor)
  P->>S: GET /questions/{id}/page, puis GET /questions/{id}
  P->>S: POST /questions/{id}/answers {answer, comment}
  S-->>P: 201 + la réponse (valid, errors)
  S-->>A: event: la réponse
  A->>S: MCP get_question {id}
```

## Modèle

**Question** : immuable une fois créée.

| Champ | Type | |
|---|---|---|
| `id` | string non vide | choisi par le client, unique ; un doublon est refusé |
| `schema` | JSON Schema | rendu octet pour octet : l'ordre des propriétés est celui de l'envoi |
| `created_at` | RFC 3339, UTC | |
| `answers` | liste de réponses | la plus ancienne d'abord |

La question peut porter une **page** HTML hébergée, qui ne figure jamais dans le JSON de la question.

**Réponse** : ajoutée, jamais modifiée ni supprimée.

| Champ | Type | |
|---|---|---|
| `answer` | JSON, optionnel | la valeur, à valider contre le schéma |
| `comment` | string, optionnel | texte libre |
| `valid` | bool | `false` si `answer` viole le schéma ; `true` sinon, y compris sans `answer` |
| `errors` | liste, seulement si `valid` vaut `false` | `[{"path": "/color", "message": "got number, want string"}]` ; `path` est un JSON Pointer dans `answer`, `""` pour la racine |
| `created_at` | RFC 3339, UTC | |

Il faut au moins `answer` ou `comment`. Un `answer` à `null` compte comme absent.

**Mode `flag`** (décision du 3 novembre 2026) : une réponse non conforme au schéma est gardée avec `valid: false` et ses `errors`, au lieu d'être refusée. C'est au lecteur de décider quoi en faire.

## Outils MCP

Endpoint : `POST /mcp`, transport streamable HTTP. Chaque outil rend son résultat en JSON dans un contenu texte ; un échec est un résultat `isError`.

| Outil | Entrée | Sortie | Échecs |
|---|---|---|---|
| `create_question` | `{id, schema}` | la question | id vide, id déjà pris, schéma invalide |
| `get_question` | `{id}` | la question et toutes ses réponses | question inconnue |
| `list_questions` | `{}` | toutes les questions, sans ordre garanti | |

## Routes HTTP

| Route | Corps | Succès | Erreurs |
|---|---|---|---|
| `GET /questions` | | `200`, liste des questions | |
| `GET /questions/{id}` | | `200`, la question | `404` |
| `POST /questions/{id}/answers` | `{"answer": <json>, "comment": "..."}` | `201`, la réponse stockée (avec `valid` et `errors`) | `400` corps illisible, `404`, `422` ni `answer` ni `comment` |
| `PUT /questions/{id}/page` | HTML brut, 1 Mio au plus | `204` ; une page existante est remplacée | `400` page vide, `404`, `413` trop grosse |
| `GET /questions/{id}/page` | | `200`, `text/html; charset=utf-8`, la page telle que déposée | `404` question inconnue ou sans page |
| `GET /questions/{id}/events` | | `200`, `text/event-stream`, ouvert jusqu'à la déconnexion | `404` |

Toute erreur HTTP a pour corps `{"error": "<message>"}`.

**Flux d'événements** : un événement par réponse, `id` = sa position (1 pour la première), `data` = la réponse en JSON sur une ligne.

```
id: 1
data: {"answer":{"color":"blue"},"valid":true,"created_at":"2026-11-03T22:35:33Z"}

```

Par défaut le flux envoie d'abord les réponses déjà postées, puis chaque nouvelle : un observateur arrivé en retard n'en manque aucune. `?after=N` saute les `N` premières, pour reprendre une surveillance là où elle s'est arrêtée.

## CORS

Les routes `/questions…` répondent aux pages de la machine : origine `null` (une page ouverte en `file://`) et origines loopback (`localhost`, `127.0.0.1`, `[::1]`, tout port, `http` ou `https`). Pour elles, serfa renvoie `Access-Control-Allow-Origin: <origine>` et `Vary: Origin`, et répond `204` au preflight (`GET, POST, PUT, OPTIONS`, en-tête `Content-Type`). Une autre origine ne reçoit aucun en-tête CORS : le navigateur l'empêche de lire les réponses. Une page hébergée par serfa est de même origine et n'en a pas besoin. `/mcp` n'émet pas de CORS.

L'origine `null` est aussi celle d'une iframe sandboxée d'un site distant : un tel site peut lire les questions, poster des réponses et déposer une page, que serfa servira ensuite sur sa propre origine. Le risque est connu ; il rejoint la sécurité sur une machine partagée (#2).

## Choix figés par le spike (3 novembre 2026)

| Sujet | Choix | Écarté |
|---|---|---|
| Où vit la page | revu le 4 novembre (#5) : l'agent part d'une page d'exemple du skill (`page.html` pour des valeurs, `briefing.html` pour une décision) et l'adapte librement, en gardant le contrat de la page | template générique déposé tel quel par défaut (choix du 3 novembre), registry de templates, moteur de rendu |
| Comment la servir | serfa héberge la page que le client dépose (`PUT /questions/{id}/page`) ; il ne génère pas de HTML | `file://` (le navigateur cadencr le refuse), petit serveur local |
| Comment l'agent apprend qu'une réponse est arrivée | `Monitor` sur `GET /questions/{id}/events` | polling par l'agent, `wait_for_answer` en long-poll, notification MCP |
| Lien avec `ask-page` | le briefing d'ask-page devient une page d'exemple du skill serfa (`briefing.html`), à côté du formulaire générique : un seul skill (#6) | skill à part avec serfa pour backend, skills indépendants |

## Points ouverts pour la milestone 2

- Contraintes sur `id` (jeu de caractères, longueur) : aujourd'hui, toute chaîne non vide.
- Ordre de `list_questions` et `GET /questions`.
- Le draft JSON Schema supporté : le POC suit la valeur de `$schema`, 2020-12 par défaut.
