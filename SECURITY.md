# Sécurité

carto lit des dépôts de code, parfois écrits par d'autres. Ce qui compte comme faille :

- une lecture ou une écriture hors du dépôt analysé et de son dossier `.carto/` ;
- un plantage, une consommation de mémoire ou de temps démesurée provoqués par un fichier piégé ;
- une page `carto html` qui exécute du contenu venu du dépôt, ou charge une ressource extérieure.

Ne l'ouvre pas en issue publique : passe par un
[signalement privé](https://github.com/neotoxicfr/carto/security/advisories/new), avec de quoi le reproduire.
Seule la dernière version reçoit des correctifs.
