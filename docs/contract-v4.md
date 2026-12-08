# Contrat v4 — Pages autonomes

Le [contrat v3](contract-v3.md) reste applicable aux questions, au dashboard, à MCP et à la preuve du serveur. Le v4 ajoute les pages autonomes et la provenance des réponses. Les pages autonomes restent en base jusqu'à leur suppression.

## Routes HTTP

| Route | Accès | Résultat |
|---|---|---|
| `PUT /pages/{id}` | Bearer | Tar `application/x-tar`. Remplace atomiquement tous les fichiers. Répond `200 {"url": "..."}` avec un lien stable. |
| `GET /pages` | Bearer | Tableau des pages, de la dernière mise à jour à la plus ancienne. Chaque entrée contient `id`, `url`, `files`, `bytes` et `updated_at`. |
| `DELETE /pages/{id}` | Bearer | Supprime la page et ses fichiers. Répond `204`, ou `404` si elle est absente. |
| `GET /p/<clé>/<id>/<chemin>` | Clé de la page | Sert le fichier demandé. Le chemin vide sert `index.html`. Le lien sans slash final redirige vers le lien avec slash. |

L'identifiant comporte un à quatre segments séparés par `/`, sur 128 caractères au plus. Chaque segment contient des lettres ASCII, des chiffres, `.`, `_` ou `-`. Les segments vides, `.` et `..` sont refusés.

Le tar doit contenir `index.html` à la racine, dont le `<body>`, lu comme un navigateur, contient un élément ou du texte : un commentaire, un `<script>` ou un `<style>` non fermé qui avale la page est refusé. Seuls les fichiers ordinaires sont acceptés. Les entrées de dossier sont ignorées. Chaque chemin de fichier est unique, relatif, en UTF-8, et fait au plus 256 octets. Les segments vides, `.` et `..`, l'antislash et les caractères de contrôle sont refusés. Les extensions acceptées, qui fixent le type de contenu, sont `html`, `css`, `js`, `json`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `avif`, `ico`, `woff2`, `woff`, `txt`, `csv` et `pdf`.

Une entrée invalide répond `400 request_invalid` avec son chemin dans `details`. Au-delà de 64 Mio de fichiers, 1 000 fichiers ou 68 Mio de tar sur le fil, le serveur répond `413 payload_too_large` et ferme la connexion HTTP/1. Un dépôt refusé conserve la page précédente.

Les fichiers restent dans SQLite depuis le schéma 2. `dump` les inclut et `restore` revalide les identifiants, chemins, extensions, tailles et fichiers d'entrée. Une copie plus ancienne est migrée au chargement. Les compteurs historiques de pages de `restore` concernent les pages de questions.

## Modèle de menace

Les pages de questions sont de confiance au sens du v3. Serfa traite les pages autonomes comme du contenu non fiable. Chaque réponse de `/p/…` porte `Content-Security-Policy: sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer` et `Cache-Control: no-cache`.

La clé est un HMAC-SHA256 de l'identifiant sous `serfa-page:` suivi du token. Le serveur compare la clé aux HMAC des préfixes possibles avant de lire la base. Une mauvaise clé répond `401`. Une clé valide avec un fichier ou un identifiant absent répond `404`. Le lien donne accès à toute la page et reste valable tant que le token est le même. Il peut figurer dans l'historique ou être exposé à un processus qui écoute sur le port lorsque serfa est arrêté. Le journal masque les clés présentes dans le chemin.

| Surface | Traitement | Test |
|---|---|---|
| Script d'une page autonome et ressource ouverte directement | Origine opaque pour le HTML et le SVG, types fixés, `nosniff`. Le garde d'origine refuse les écritures avec `Origin: null`. | `standalone_page_is_sandboxed`, `standalone_page_types` |
| Lien autonome | Clé par page, distincte des clés des questions et du dashboard. | `standalone_page_keys` |
| Chemin | Décodage unique par segment, recherche exacte en base, aucune liste de répertoire. | `standalone_page_paths` |
| Taille | 64 Mio de fichiers, 1 000 fichiers. | `standalone_page_limits` |
| Hébergement lancé par une session ou un skill | Publication avec `serfa publish`. | `the_skill_never_serves_a_page_itself` |
| Adresse d'écoute hors bouclage | Refusée au démarrage, avant d'écouter, sans créer ni base ni token : `127.0.0.1`, `[::1]`, ou `localhost` s'il ne résout qu'en bouclage. `0.0.0.0` et `::` sont refusés. Le garde `Host` reste contre le DNS rebinding. | `an_address_off_loopback_is_refused`, `serve_listens_on_what_it_checked` |
| En-tête `Host` | Un seul, sous la forme `hôte` ou `hôte:port` : l'hôte vaut `localhost`, `127.0.0.1` ou `[::1]`, le port va de 1 à 65535 sans zéro en tête, la règle de la CLI. Un userinfo, un chemin, une requête, un fragment, un port vide ou non numérique, une espace ou un second `Host` répondent `403 forbidden_origin`, sur `/mcp` comme ailleurs (#131). Le garde d'origine compare l'`Origin` à ce même `Host`. Le message du refus ne recopie du `Host` reçu que 64 caractères au plus, échappés ; le journal n'en garde rien (#135). Une cible en forme absolue (`GET http://hôte/chemin`) répond `403 forbidden_origin`, même si elle nomme serfa : RFC 9112 la fait passer avant `Host`, et serfa n'est pas un proxy (#135). | `host_is_a_strict_authority`, `a_refused_host_is_cut_and_escaped`, `a_target_in_absolute_form_is_refused`, `loopback_only` |

Les images, feuilles de styles et scripts classiques relatifs se chargent. L'origine opaque interdit l'accès au stockage de serfa. Sans CORS, elle bloque les polices, les modules et la lecture par `fetch` de ressources même voisines. Les gardes loopback et d'origine du v3 s'appliquent aussi aux nouvelles routes. Le v4 conserve les outils MCP du v3.

## Provenance des réponses (#17)

Chaque réponse JSON contient `provenance`, le justificatif vérifié par le serveur lors de l'écriture. Le champ est visible dans MCP, dans les réponses HTTP et dans les événements SSE.

| Valeur | Justificatif |
|---|---|
| `account_token` | Le token du compte transmis en Bearer. Il prime si la clé de question est aussi valide. |
| `question_key` | La clé de la question transmise par le cookie autorisé. |
| `unknown` | Aucun justificatif enregistré, par exemple pour une réponse créée avant le schéma SQLite 3. |

Le corps de `POST /questions/{id}/answers` accepte uniquement `answer` et `comment`. Le serveur déduit la provenance de l'authentification. Le contenu de la réponse et le commentaire restent non fiables, quel que soit le justificatif. L'identité de l'auteur et l'intervention d'un humain restent indéterminées.

Le schéma SQLite 3 donne `unknown` aux réponses existantes. `dump` et `restore` conservent le champ et la restauration d'une sauvegarde plus ancienne applique le même défaut. `restore` reprend la provenance de la copie telle quelle : une copie retouchée avec `sqlite3` peut l'avoir changée, comme le reste de ses lignes, et seul le détenteur du token peut la recharger.
