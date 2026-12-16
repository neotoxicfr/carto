<div align="center">

# carto

**La carte d'un dépôt de code, pour toi et pour tes agents IA** : qui appelle quoi, ce qu'un changement peut
toucher, les grands blocs, le code mort probable, une carte texte à la taille d'un prompt. Hors ligne, sans IA.

![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)
![Langages](https://img.shields.io/badge/lit-C%20%7C%20C%2B%2B%20%7C%20Rust%20%7C%20Go%20%7C%20Python%20%7C%20JS%2FTS%20%7C%20Java%20%7C%20C%23%20%7C%20Bash-555)
![Plateformes](https://img.shields.io/badge/binaires-Windows%20%7C%20Linux%20amd64%20%7C%20arm64-2496ED)
![Licence](https://img.shields.io/badge/licence-MIT-blue)

</div>

carto lit un dépôt avec les grammaires [tree-sitter](https://tree-sitter.github.io/), range ses définitions et
leurs liens dans une base SQLite (`.carto/graph.db`), puis répond à des questions. Un seul exécutable, aucun
service, aucun appel réseau, aucun modèle de langage : c'est rapide et ça ne coûte rien. Sur un dépôt de
1,2 million de lignes en neuf langages, la lecture complète prend 4 s, la mise à jour après un fichier modifié
moins de 2 s.

Il reprend ce que font de mieux [code-review-graph](https://github.com/tirth8205/code-review-graph) (graphe des
appels, impact d'un changement) et [Graphify](https://github.com/Graphify-Labs/graphify) (blocs et carte visuelle),
en corrigeant ce qui les rend bruyants sur un gros dépôt multi-langage.

## Démarrer

Télécharge l'exécutable de ta plateforme dans les [releases](https://github.com/neotoxicfr/carto/releases), ou :

```sh
cargo install --git https://github.com/neotoxicfr/carto --tag v0.1.0
```

Puis, à la racine d'un dépôt :

```sh
carto index --exclude third_party/     # lit le dépôt (ne relit ensuite que ce qui a changé)
carto map --budget 60                  # carte texte pour un prompt (60 Ko au plus)
carto callers ma_fonction              # qui l'appelle
carto impact src/parser.rs --depth 3   # ce qu'un changement de ce fichier peut toucher
carto report > carte.md                # le dépôt en une page
carto html                             # .carto/map.html, la carte visuelle
```

## Les commandes

| Commande | Ce qu'elle donne |
|---|---|
| `index` | Lit le dépôt (`.gitignore` respecté, `--exclude` en plus) ; fichiers générés et minifiés listés, pas lus. |
| `callers`, `callees` | Appels entrants ou sortants d'un nom, de `chemin:nom` ou d'un fichier, avec la confiance du lien. |
| `impact` | Tout ce qui dépend de la cible, jusqu'à `--depth` niveaux. |
| `reach` | Ce qui est atteint depuis des points de départ listés dans un fichier (une fonction « à chaque image », un `main`…). |
| `dead` | Pistes de code mort : rien n'y mène **et** son nom n'est écrit nulle part ailleurs dans le dépôt (chaîne, configuration, doc comprises). À vérifier, jamais à supprimer d'office. |
| `dupes` | Fonctions au corps identique (5 lignes et plus). |
| `map` | Carte texte pour un agent : fichiers, définitions avec leur ligne et la première ligne de leur commentaire ; au-delà du budget, les plus appelées d'abord, puis les dossiers. `--scope` pour une zone. |
| `report` | Une page Markdown : langages, blocs, liens entre blocs, fonctions-pivots, cycles entre dossiers, appels entre langages, qualité de lecture. |
| `html` | Une page autonome (aucune ressource extérieure) : les blocs en cercles, leurs liens, un clic pour le détail. |

## Comment c'est fait

carto ne compile rien et ne connaît pas les types : il relie un appel à une définition **par son nom**, et dit
à quel point il en est sûr :

- `file`, `dir` : définie dans le même fichier, dans le même dossier ;
- `type` : appel qualifié (`Foo::new`, `Self::f`, `A::run`) vers la méthode de ce type ;
- `unique` : la seule définition de ce nom dans le langage ;
- `ffi` : appel entre langages **déclaré** (bloc `extern "C"` en Rust, fonction Rust `extern "C"`/`#[no_mangle]`) ;
- `ambiguous` : plusieurs candidats (6 au plus), affichés seulement avec `--loose`.

Pour que le graphe reste lisible, il écarte ce qui ne dit presque rien :
- les noms de la bibliothèque standard (`unwrap`, `push_back`, `append`…), reliés seulement dans leur fichier ;
- un appel par valeur (`x.f()`) qui a plusieurs candidats ;
- un appel vers une autre crate Rust que le fichier n'importe pas ;
- un appel du code de production vers les tests.

Ses limites, à garder en tête :
- les macros C/C++ mal comprises par la grammaire font perdre des liens ; le rapport liste ces fichiers ;
- les pointeurs de fonction et les appels dynamiques restent invisibles ;
- un appel fait par nom dans une chaîne n'est pas relié, mais il protège la fonction de `dead`.

Langages lus : C, C++, Rust, Go, Python, JavaScript, TypeScript/TSX, Java, C#, Bash. Ajouter un langage revient
à ajouter sa grammaire et sa requête dans `src/lang.rs`.

## Avec Claude Code

Le dossier [`skill/`](skill/SKILL.md) contient un skill qui dit à l'agent quand et comment s'en servir : carte
texte collée en tête des prompts d'agents, `impact` avant une modification, `dead` comme liste de pistes.

## Licence

[MIT](LICENSE).
