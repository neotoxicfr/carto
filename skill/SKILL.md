---
name: carto
description: Carte d'un dépôt de code (C, C++, Rust, Go, Python, JS/TS, Java, C#, Bash) par l'outil carto, hors ligne et sans IA — qui appelle quoi, impact d'un changement, blocs, code mort probable, carte texte à coller en tête d'un prompt d'agent. À utiliser avant d'explorer un dépôt inconnu ou gros, avant de modifier une fonction appelée ailleurs, pour préparer des agents, ou pour « où est utilisé X », « qu'est-ce que ça casse », « code mort », « carte du code ».
---

# carto

Un exécutable (`carto`, dans le PATH) qui lit un dépôt avec tree-sitter et range définitions et appels dans
`.carto/graph.db` (à ignorer par git). Rapide : quelques secondes pour un million de lignes, puis seuls les
fichiers modifiés sont relus. Toutes les commandes prennent `-C <racine>` (défaut : dossier courant).

## Quand s'en servir

- **Dépôt inconnu ou gros** : `carto index` puis `carto map` (ou `carto report`) avant d'ouvrir des fichiers.
  La carte remplace la lecture à l'aveugle ; ensuite lire seulement les fichiers qu'elle désigne.
- **Avant de modifier une fonction** : `carto callers <nom>` et `carto impact <nom ou fichier>`, pour savoir
  quoi relire et quoi tester.
- **Agents** : la sortie de `carto map --budget N` se colle VERBATIM en tête de chaque prompt d'agent (même
  préfixe pour tous, donc en cache) ; `--scope <dossier>` pour une carte par mission.
- **Ménage** : `carto dead` et `carto dupes` donnent des pistes, jamais une liste à supprimer.

## Les commandes

```sh
carto index [--exclude third_party/ ...]   # à relancer après des modifications (incrémental)
carto map [--budget 60] [--scope src/x/] [--tests]   # carte texte, budget en Ko (60 Ko ≈ 15 à 20 k jetons)
carto callers <cible> [--loose]            # cible : nom, chemin:nom, ou fichier
carto callees <cible> [--loose]
carto impact <cible> [--depth 3] [--loose]
carto reach <fichier-de-points-de-départ> [--depth 12] [--list]
carto dead                                 # pistes de code mort
carto dupes                                # fonctions au corps identique
carto report                               # une page Markdown : blocs, pivots, cycles entre dossiers
carto html [--out fichier]                 # page visuelle autonome (.carto/map.html)
```

`reach` prend un fichier texte, une cible par ligne (les fonctions appelées par l'extérieur : `main`, boucle
de jeu, gestionnaires de routes…), et dit tout ce qui en est atteint.

## Lire les résultats

Les liens sont faits **par nom**, sans compilation : chacun porte sa confiance.
- `file`, `dir`, `type`, `unique`, `ffi` : sûrs en pratique, affichés par défaut.
- `ambiguous` : plusieurs définitions possibles ; seulement avec `--loose`, à vérifier dans le code.

Ce que carto ne voit pas :
- pointeurs de fonction, appels dynamiques, réflexion ;
- appels à travers des macros C/C++ que la grammaire comprend mal (le rapport liste les fichiers mal lus) ;
- les noms de la bibliothèque standard (`push`, `append`…), reliés seulement dans leur propre fichier.

Donc :
- une absence d'appelant n'est pas une preuve ; avant d'affirmer « inutilisé », chercher le nom avec grep ;
- `dead` a déjà écarté les noms écrits ailleurs dans le dépôt (chaînes, configuration, doc), mais une piste
  reste à vérifier ;
- annoncer un résultat comme « d'après la carte » quand il n'a pas été vérifié dans le code.
