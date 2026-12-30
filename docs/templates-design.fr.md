# Serfa · Choisir et personnaliser une page HTML

Le **schéma JSON** définit la réponse attendue. La **page HTML** présente la décision et recueille la réponse. Les [deux modèles de Serfa](../skills/serfa/SKILL.md) embarquent leur script et leur CSS. Vous pouvez les copier et les adapter.

## Du lien à la décision

1. **Créer le formulaire.** Avec le serveur local en marche et l’identifiant `q1` libre, associez le [schéma de publication](../examples/quickstart/schema.json) à la page générique depuis la racine du dépôt.

   ```sh
   serfa ask q1 --schema examples/quickstart/schema.json --page skills/serfa/page.html
   ```

2. **Ouvrir la page** avec le lien privé affiché après `page:`. [Serfa](../server/src/http.rs) échange la clé contre un cookie et recharge la page sans la clé. Le script lit `q1` dans l’URL et charge le formulaire avec `GET /forms/q1`.
3. **Choisir « Thursday » puis « Send ».** La page envoie `{"answer":{"day":"Thursday"},"comment":""}` à `POST /forms/q1/answers`, affiche le résultat et actualise [l’historique](../examples/quickstart/form.png).
4. **Relire la réponse** avec `serfa show q1 --json` ou suivre les envois avec [`serfa watch q1 --json`](cli.md). Avant de poursuivre, vérifiez que la dernière réponse est valide et contient `answer.day`. Le [serveur](../core/src/lib.rs) conserve les réponses non conformes avec `valid: false` et leurs erreurs. Un commentaire seul peut être valide.

Depuis la [version 0.1.1](releases/v0.1.1.md), le [tableau de bord](dashboard.md) s’ouvre sur **To answer**. Cet onglet regroupe les formulaires sans réponse ou dont la dernière réponse est non conforme. Les autres figurent dans **Answered**. La liste s’actualise à votre retour.

## Où personnaliser le parcours

| Besoin | Point de départ | Ce qu’on peut changer |
| --- | --- | --- |
| Recueillir une valeur | [page.html](../skills/serfa/page.html) | Dans le schéma, `title` et `description` donnent les libellés et les aides. La fonction `field()` affiche les valeurs de `enum` en boutons radio. Les tableaux et objets imbriqués se saisissent en JSON brut. |
| Expliquer un arbitrage | [briefing.html](../skills/serfa/briefing.html) et [briefing.json](../skills/serfa/briefing.json) | Adaptez les cartes et le classement dans `<main>`. Faites correspondre chaque `data-key` à une propriété du schéma. Avec `data-show-if="archi=queue"`, le stockage apparaît uniquement si la personne choisit une file d’attente. Le script exclut les sections masquées et place les nuances dans `comment`. |
| Montrer un résultat | [announcement.html](../examples/quickstart/announcement.html) | `serfa publish` sert une page autonome avec les ressources indiquées, sans formulaire ni collecte intégrée. |

**Design.** Dans le CSS de chaque modèle, modifiez sous `:root` `--accent` pour les actions et `--line` pour les bordures. Le briefing conserve un brouillon local et suit le thème du système. Le [tableau de bord](../server/src/dashboard.html) définit ses propres palettes claire et sombre.

**Limites.** Chaque formulaire accepte un fichier HTML de 1 Mio maximum, remplaçable avec `serfa upload <id> <page.html>`. Modifier le schéma demande un nouvel identifiant.

## Trois pistes à tester

- Présenter « Tuesday » et « Thursday » sur deux cartes avec une conséquence par jour, en conservant les valeurs JSON.
- Conserver la saisie après une erreur et afficher le message près du champ indiqué par `errors[].path`.
- Ajouter un mode sombre au formulaire générique en reprenant les couleurs du tableau de bord.
