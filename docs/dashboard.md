# Dashboard de serfa

Une page, servie par serfa à `/`, qui liste les questions de la plus récente à la plus ancienne, comme Hacker News. Une barre de recherche filtre la liste à chaque frappe. Le dashboard est en lecture seule : chaque ligne mène à la page de sa question, où l'on répond déjà. Écrit par le spike #4 (4 novembre 2026), pour la milestone 4.

La page servie à `/` est [`server/src/dashboard.html`](../server/src/dashboard.html), embarquée dans le binaire (#33). Elle est partie du prototype du spike, qu'elle remplace. Le contrat est le [v3](contract-v3.md).

## Le parcours

```mermaid
sequenceDiagram
  participant T as Terminal
  participant N as Navigateur
  participant S as serfa
  T->>T: serfa dashboard (lit le token, calcule la clé)
  T-->>N: http://127.0.0.1:7777/#key=<clé du dashboard>
  N->>S: GET / (sans clé : le fragment reste dans le navigateur)
  S-->>N: 200, la page
  N->>N: clé rangée en localStorage, fragment effacé de l'adresse
  N->>S: GET /questions (Authorization: Bearer <clé du dashboard>)
  S-->>N: 200, questions, la plus récente en tête, avec page_url
  N->>S: clic sur une ligne : GET /questions/{id}/page?key=… (contrat v2)
```

## La clé du dashboard

Le dashboard lit toutes les questions, et ses liens mènent à toutes les pages : qui le tient peut lire chaque question et y répondre. Sa clé ne doit donc pas voyager comme celle d'une page.

- **La clé** : HMAC-SHA256 du message vide sous le token, en hexadécimal. Aucune question n'a l'id vide (le cœur le refuse), donc aucune clé de page ne lui est égale. Un test garde cette propriété.
- **Le lien** : `http://<hôte>/#key=<clé>`, affiché par `serfa dashboard`. La CLI calcule la clé depuis le fichier token, comme elle calcule le lien d'une page (`docs/cli.md`). Le lien n'est écrit ni dans le journal de `brew services`, lisible par tous les comptes (#17), ni dans la conversation d'un agent.
- **Le fragment** : le navigateur ne l'envoie jamais, ni au serveur, ni dans un `Referer`. La page le lit, range la clé en `localStorage`, puis l'efface de l'adresse (`history.replaceState`). L'adresse d'origine peut rester dans l'historique du navigateur, comme le `?key=` d'une page.
- **Le stockage plutôt qu'un cookie** : un cookie part vers tous les ports de `127.0.0.1` (constat de #20), donc vers le serveur d'un autre compte dès qu'une de ses pages est ouverte. Le `localStorage` est propre à l'origine, port compris. Mesuré le 4 novembre 2026 sous Chrome : la clé rangée par `127.0.0.1:7792` est invisible depuis `127.0.0.1:7793`, et elle persiste d'une ouverture à l'autre.
- **L'envoi** : `Authorization: Bearer <clé du dashboard>`, sur `GET /questions` seulement. La clé n'ouvre ni une question seule, ni une page, ni `/mcp`, ni aucune écriture. Rien ne part automatiquement : le dashboard n'ouvre aucune surface CSRF.
- **Un `401`** efface la clé rangée, et la page demande le lien de `serfa dashboard`. Un nouveau token invalide donc le dashboard comme les pages.
- **Ce qu'elle ne protège pas** : le script d'une page de question lit le `localStorage` de l'origine, donc la clé. Les pages sont de confiance (contrat v2), et elles lisent déjà toute question dont ce navigateur a ouvert la page.

## Ce que serfa fournit

| Route | Accès | Change |
|---|---|---|
| `GET /` | aucun | nouvelle : la page du dashboard, HTML embarqué dans le binaire. Elle ne porte aucune donnée. C'est la seule route ouverte sans token ni clé, avec `GET /proof` (#17), et le `Host` reste vérifié. |
| `GET /questions` | Bearer, **ou la clé du dashboard** | la plus récente en tête ; chaque question gagne `page_url`, son lien à clé (le même que celui que renvoie `PUT /questions/{id}/page`), ou `null` si elle n'a pas de page |

`GET /questions` garde sa forme : des questions complètes, schémas et réponses compris, les mêmes que `serfa list --json`. C'est la page qui en tire chaque ligne. Tout part à chaque chargement : 4 Ko pour 12 questions, et sans doute quelques Mo après des milliers, puisque serfa ne purge rien. On mesurera avant d'ajouter une vue résumé. Quand `GET /questions` sera paginée (#11), le dashboard suivra le curseur jusqu'au bout, comme `serfa list`.

Ces changements sont dans le [contrat v3](contract-v3.md). La liste suit l'ordre d'insertion inversé (`rowid`), stable même à `created_at` égaux, mais pas à un `VACUUM`, qui peut renuméroter ce `rowid` implicite (points ouverts du v3).

## Une ligne

```
Rétention des réponses : 90 jours ?
non conforme · 1 réponse · il y a 2 h · retention-90j
```

- **Titre** : le `title` du schéma, sinon l'id. C'est le lien vers `page_url`. Une question sans page s'affiche en gris, sans lien.
- **État**, tiré de la dernière réponse : `en attente` (aucune réponse), `répondue` (valide, ou un commentaire seul), `non conforme` (`valid: false`).
- Le **nombre de réponses**, l'**âge** (« il y a 2 h ») et l'**id**.
- **Contenu non fiable** (#17) : l'id, le titre et le reste viennent de clients non fiables. Tout passe par `textContent`, jamais par `innerHTML`. Le prototype est vérifié avec un id `<script>…` et un titre `<img onerror>`.

## La recherche

Sous-chaîne, dans le titre et l'id, sans casse ni accents (« retention » trouve « Rétention »), à chaque frappe et sans requête au serveur. Une recherche vide montre tout. Sans résultat, la page affiche « Aucun résultat. ».

## Choix du spike

| Sujet | Choix | Écarté |
|---|---|---|
| Technique | une page HTML autonome en JS natif, embarquée dans le binaire (`include_str!`), sur le modèle de `skills/serfa/page.html` | htmx, une SPA : une dépendance ou un build pour une liste et un champ |
| Temps réel | aucun : on recharge la page | un flux SSE de toute la liste : une route de plus, sans besoin connu |
| Ligne sans page | affichée sans lien | masquée : la question existe et attend peut-être une réponse par MCP ou par la CLI |

## Choix tranchés par Baptou (4 novembre 2026)

| Sujet | Choix | Écarté, et pourquoi |
|---|---|---|
| Authentification | une clé du dashboard, dans le fragment du lien, gardée en `localStorage` et envoyée en `Authorization` | un cookie, comme les pages : il part vers tous les ports, donc vers le serveur d'un autre compte, avec une clé qui lit tout et répond à tout. C'est presque le « token en cookie » écarté le 4 novembre. Un code à usage unique : un état côté serveur et une commande à chaque ouverture, pour un gain faible face au fragment, qui ne part nulle part |
| Ligne et API | la ligne du prototype ; `GET /questions` garde sa forme, gagne l'ordre (la plus récente en tête) et `page_url`, et la page calcule état et nombre | une vue résumé côté serveur : une seconde forme de question à tenir et à tester, pour un volume qui ne gêne pas encore ; une ligne enrichie d'un extrait de réponse : deux fois plus haute, et un contenu non fiable de plus |

## Vérifié dans le navigateur

Le prototype a tourné dans le navigateur cadencr contre un serfa de test (le serveur Rust de `main`, données jetables). Comme `/` et la clé du dashboard n'existent pas encore, un proxy jetable jouait les deux nouvelles routes sur une seule origine. Il servait la page, acceptait la clé sur `GET /questions`, inversait l'ordre et ajoutait `page_url`, puis passait tout le reste à serfa tel quel. Le parcours vérifié :
- sans clé, la page demande le lien ;
- avec le lien, la clé est rangée et effacée de l'adresse, et la liste se charge, la plus récente en tête ;
- la recherche filtre bien (« retention », « POC », un terme absent) ;
- un clic sur une ligne passe par le relais du contrat v2 jusqu'à la page de la question, et la réponse envoyée est acceptée ;
- une mauvaise clé efface la clé rangée.

Deux constats sont pris en compte dans le prototype ou dans cette doc :
- **Un lien collé dans un onglet déjà ouvert sur `/`** ne change que le fragment, et rien ne se recharge. La page se recharge donc sur `hashchange`.
- **Le navigateur cadencr isole le stockage de chaque onglet** : un second onglet ne retrouve pas la clé. La persistance a été vérifiée sous Chrome, avec un profil qui dure.

## Ce que `serfa dashboard` calcule (#34)

La commande ne fait qu'afficher le lien ; le serveur l'accepte déjà (#33).

- **Le token** : le fichier `token` à côté de la base, lu comme pour les autres commandes (`docs/cli.md`, code `7` s'il manque).
- **La clé** : `serfa::token::dashboard_key(token)`, la fonction du serveur, puisqu'ils partagent le binaire. C'est HMAC-SHA256 du message vide, avec pour clé HMAC les 64 caractères du token tels quels (pas les 32 octets décodés), en hexadécimal minuscule.
- **Le lien** : `http://<addr>/#key=<clé>`, `<addr>` venant de `--addr` ou `SERFA_ADDR` (`127.0.0.1:7777` par défaut), loopback seulement. `localhost` est refusé (#17) : le navigateur pourrait le résoudre en `[::1]`, où un autre compte peut écouter. La commande garde toujours la même forme d'adresse. Les liens de page suivent l'hôte que le navigateur a envoyé, donc restent sur cette origine.
- **Où il va** : la sortie standard d'un terminal. Jamais en argument d'une commande (`open <lien>` le montre à `ps`) ni dans le journal de `brew services`. Un agent ne lance pas `serfa dashboard` : le lien finirait dans sa conversation.

## Vérifié dans le navigateur (#33)

Le serveur de la branche, sur un port et des données jetables, dans le navigateur cadencr : sans clé, la page demande le lien ; le lien collé dans l'onglet déjà ouvert sur `/` recharge la page, range la clé et efface le fragment ; la liste vient la plus récente en tête ; un id `<script>alert(1)</script>` et un titre `<img src=x onerror=alert(2)>` s'affichent en texte (aucune image, aucun script ajouté) ; la recherche filtre (« couleur », « retention » trouve « Rétention », « POC », un terme absent donne « Aucun résultat. ») ; la question sans page s'affiche en gris, sans lien ; un clic mène par le relais du v2 à la page de la question, où la réponse est acceptée, et la ligne passe à « répondue » ; une mauvaise clé efface la clé rangée.

## Issues d'implémentation

Sur la milestone 4 :

| Issue | Tranche | Bloquée par |
|---|---|---|
| #33 | `GET /` et la page, clé du dashboard, `GET /questions` trié avec `page_url`, contrat | #13 |
| #34 | `serfa dashboard` affiche le lien | #33, #25 |
