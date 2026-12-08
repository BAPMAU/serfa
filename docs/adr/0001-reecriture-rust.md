---
status: accepted
---

# serfa passe à Rust, en ports/adapters sur SQLite

On réécrit serfa en Rust. Le spike #2 (3 et 4 novembre 2026) a mesuré un prototype qui passe les tests du POC Go, contrat v1 compris. Le Rust divise par deux le binaire et par trois la mémoire d'un service qui tourne toute la journée sous `brew services`. Il coûte une compilation 8 fois plus lente et 8 fois plus de dépendances, des coûts payés à l'installation et pas à l'usage. Aucun motif n'avait été fixé d'avance : la décision repose sur ces mesures. La réécriture est de toute façon nécessaire (SQLite, token, traitement des erreurs de #11) ; on la fait donc dans le langage qui gagne à l'exécution.

## Mesures

Prototype `rust/` contre le POC Go de main (contrat v1), sur un Mac Apple Silicon. Script : `rust/bench/measure.sh`, retiré à la bascule (#13) ; il reste lisible au commit `a4df1f2`.

| Critère | Go (POC) | Rust (spike) |
|---|---|---|
| Binaire (strippé) | 8,7 Mo | **4,7 Mo** (`opt-level = "z"` ; 8,3 Mo en `opt-level = 3`) |
| Mémoire au repos (RSS) | 14,9 Mo | **5,2 Mo** |
| Mémoire après 500 réponses et 50 lectures | 20,6 Mo | **8,6 Mo** |
| Démarrage, jusqu'à la première réponse HTTP (médiane de 20) | 9,5 ms | **5,2 ms** |
| Compilation à froid (release) | **5,5 s** | 45 s |
| Boucle de travail : retoucher un fichier et relancer les tests | **1,8 s** | 2,9 s |
| Dépendances | **18 modules** | 141 crates |
| Lignes de code hors tests | **≈ 490** (store JSON) | ≈ 1 040, dont 200 pour SQLite et 60 pour le garde loopback |
| Lignes de test | 338 | 660 (7 tests du cœur, 5 tests de contrat) |

**Effort d'écriture.** Le prototype a été écrit en une session, et il a compilé du premier coup. Deux frictions seulement :
- l'API de `rmcp` 3.x se lit dans ses sources et ses tests, car le README ne montre pas le serveur HTTP ;
- sur macOS, `strip = true` casse les proc-macros : il faut `[profile.release.build-override] strip = false`.

Le temps de compilation est le vrai coût, surtout pour une formule brew qui compile depuis les sources.

## Architecture

```mermaid
flowchart LR
  subgraph Adapters entrants
    MCP["MCP · rmcp<br/>streamable HTTP"]
    HTTP["HTTP · axum<br/>CORS, page, SSE"]
  end
  subgraph core["serfa-core · aucune dépendance"]
    UC["Serfa<br/>cas d'usage"]
    DOM["Question, Answer<br/>invariants, mode flag"]
  end
  subgraph Adapters sortants
    SQL[("SQLite · rusqlite")]
    JS["JSON Schema · jsonschema"]
    CLK["Horloge système"]
    SIG["Signal · tokio broadcast"]
  end
  MCP --> UC
  HTTP --> UC
  UC --- DOM
  UC -->|Store| SQL
  UC -->|SchemaValidator| JS
  UC -->|Clock| CLK
  UC -->|AnswerSignal| SIG
  SIG -.réveille.-> HTTP
```

- **Le cœur** (`core/`) porte les invariants : une question immuable dont l'id unique est choisi par le client, des réponses ajoutées sans jamais être modifiées, au moins une réponse ou un commentaire, une page de 1 Mio au plus, et le mode `flag`. Le JSON y reste du texte, que le validateur est seul à analyser : le cœur n'en lit que la profondeur (les crochets hors des chaînes), une règle d'entrée commune à toutes les interfaces (#11).
- **Les ports** (traits du cœur) : `Store`, `SchemaValidator`, `Clock` et `AnswerSignal` (« une réponse est arrivée »). Le flux SSE s'abonne au signal, puis relit le store.
- **Le cœur est synchrone.** Les adapters entrants l'appellent dans `spawn_blocking`, parce que SQLite bloque.
- La CLI (#3) sera un adapter entrant de plus.

## Choix tranchés par Baptou

| Sujet | Choix | Écarté, et pourquoi |
|---|---|---|
| Crate SQL | `rusqlite` avec `bundled` | `sqlx` : SQLite n'a qu'un écrivain et reste bloquant sous le pool async ; il faudrait un port `Store` async ; le cache `.sqlx` est à tenir à jour ; et sqlx tire 148 crates, contre 10. |
| Sécurité | loopback durci **et** token par utilisateur, dès la première version Rust | le loopback durci seul, qui laisse ouverts les autres comptes et l'iframe d'origine `null` ; le socket Unix, que le navigateur ne peut pas joindre |
| Distribution | formule brew compilée depuis les sources (`depends_on "rust" => :build`) | cargo-dist et les bottles : le dépôt est privé, et brew télécharge les binaires sans s'authentifier |

La gate « distribution » n'a pas reçu de réponse : on applique le choix par défaut annoncé. Le dépôt a désormais une CI (#9), ce qui retire un obstacle à cargo-dist, mais pas celui du dépôt privé. À revoir si le dépôt devient public ou si serfa s'installe sur plusieurs machines.

Le durcissement est déjà dans le spike :
- un `Host` qui n'est pas loopback est refusé, ce qui bloque le DNS rebinding ;
- une écriture venant d'une `Origin` distante est refusée, ce qui bloque le POST aveugle ;
- le dossier de données est créé en 0700.

Le token (#12) change le contrat :
- l'agent envoie `Authorization: Bearer` ;
- la page s'ouvre par un lien à jeton, qui pose un cookie `SameSite=Strict`.

## Conséquences

- `go test` et `cargo test` cohabitent jusqu'à la bascule (#13). Le POC Go reste la version installée tant que la formule n'a pas basculé.
- Les crates retenues : `rmcp` 3.8 (streamable HTTP, `Host` validé par défaut), `axum` 0.8, `jsonschema` 0.60 sans ses features par défaut (pas de résolution de `$ref` par le réseau ni par fichier) et `rusqlite` 0.41. `serde_json` est compilé avec `preserve_order` (l'ordre des propriétés d'un schéma est gardé) et `raw_value` (le JSON stocké ressort tel quel).
- Le schéma SQLite porte sa version dans `PRAGMA user_version` (1 depuis #11) : une évolution ajoute une étape de migration, jouée en une transaction, et une base plus récente que le binaire est refusée.
- Hors du spike, et renvoyés à des issues de la milestone 2 : la rétention (#14), l'import des données du POC (`~/.serfa/store.json`, #15) et le traitement exhaustif des erreurs (#11).
