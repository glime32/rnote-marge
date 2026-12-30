# Rnote marge, ma version modifiée de Rnote

**[Rnote](https://github.com/flxzt/rnote) est le logiciel de Felix Zwettler (flxzt) et de ses contributeurs.** Pour l'installer, le soutenir ou suivre son actualité, c'est chez lui : [github.com/flxzt/rnote](https://github.com/flxzt/rnote).

Ici, c'est un fork personnel de la version 0.14.2, modifié par glime32 en novembre et décembre 2026. Il n'est ni officiel ni relu par son auteur. Un bug vu dans cette version est sans doute le mien : écris-le [ici](https://github.com/glime32/rnote-marge/issues), pas chez lui.

*A personal, unofficial fork of Rnote 0.14.2, tuned for a left-handed student taking lecture notes. Please report its bugs here, never to the Rnote project.*

<p align="center"><img src="misc/marge/feuille.webp" width="820" alt="Dessin : feuille noire lignée avec une marge, un triangle redressé, et la loupe en bas où le mot limite est écrit en grand"></p>

*Dessin, pas une capture : la feuille avec sa marge, un triangle redressé, et la loupe en bas.*

Je suis gaucher et je prends mes cours avec ma version. Cette copie publique compile et passe les essais du moteur, mais elle n'a pas encore servi telle quelle : il lui manque les parties liées à mes cours et à mes comptes.

## Ce qui change

| Changement | Date |
|---|---|
| Feuilles lignées avec une marge, et un espace en haut et en bas, comme dans Xournal++ | 19/11/2026 |
| Barres noires, puis icônes en couleur dessinées à partir de Tabler | 19/11 au 19/12/2026 |
| Gomme de taille fixe à l'écran | 20/11/2026 |
| Les barres s'effacent pendant que j'écris | 21/11/2026 |
| Boutons « Nouvelle feuille », « Insérer de l'espace » et « Revenir au dernier trait » | 21/11/2026 |
| Double tape : la dernière chose écrite s'affiche en grand | 21 au 24/11/2026 |
| Paume ignorée à gauche du stylet, donc pour un gaucher | 24/11 au 15/12/2026 |
| Gros boutons annuler et rétablir en bas à droite | 24/11/2026 |
| Loupe : une bande en bas de l'écran où l'on écrit en grand, posé en petit sur la feuille | 24/11/2026 |
| Coller une zone de l'écran sous le dernier trait (avec Spectacle, sous KDE) | 24/11/2026 |
| Chrono d'examen, calendrier des brouillons, couleurs les plus utilisées en tête | 24/11/2026 |
| Nom du dossier et date en haut de chaque feuille | 24/11/2026 |
| Le trait est dessiné un peu en avance sur la pointe (8 ms) | 24/11 au 01/12/2026 |
| La page remonte quand j'écris en bas, et glisse le long de la ligne au bord droit | 25/11 au 15/12/2026 |
| Droite, cercle, flèche et triangle redressés quand la pointe reste posée 2 s au bout du trait | 21/11 au 22/12/2026 |
| Journal des traits et des gestes, sur l'ordinateur seulement, pour comprendre un bug (`~/.local/state/journaux/rnote`) | 23/12/2026 |
| Icônes de la barre dans la couleur du thème GTK, au lieu d'un dégradé | 30/12/2026 |
| Menu plus court : sans don, raccourcis clavier (Ctrl+? les montre toujours), mode développeur, thème de couleur ni côté de la barre (`gsettings set com.github.flxzt.rnote righthanded true` ou `false`) | 30/12/2026 |
| Barre du haut cachée : elle vient quand le stylet ou la souris survole le bord haut, ou quand un doigt le touche | 30/12/2026 |
| Barres et palette plus petites, en trois tailles | 30/12/2026 |
| Les boutons de la barre du haut rangés dans un menu déroulé, avec leur nom | 30/12/2026 |

Quelques réglages se font par un petit fichier dans `~/.config/rnote-marge/` :

| Fichier | Contenu |
|---|---|
| `paume` | `gauche` (au départ), `stylet` (tout doigt est ignoré pendant l'écriture) ou `rien` |
| `pointe` | avance du trait en millisecondes, `8` au départ, ou `aucune` |
| `taille` | taille des barres : `compact`, `plus` (au départ) ou `tres` |
| `remontee` | `88 20 60 5` au départ : où la page commence à suivre, de combien, à quelle vitesse, largeur des bords ; ou `aucune` |

## Compiler

**Download:** [latest release](https://github.com/glime32/rnote-marge/releases/latest), built for Linux x86-64.

Linux seulement, essayé sur CachyOS avec KDE. Il faut Rust, `jq` et le Rnote normal déjà installé : cette version se sert de ses réglages et de ses bibliothèques.

```sh
git clone --depth 1 https://github.com/glime32/rnote-marge
cd rnote-marge
sh tools/construire.sh             # pose ~/.local/bin/rnote-marge
sh tools/marge.sh                  # feuilles noires lignées avec une marge
sh tools/construire.sh --retirer
```

Il garde l'identifiant de Rnote (`com.github.flxzt.rnote`) et ne tourne pas en même temps que lui.

## Licence

GPL-3.0-or-later, celle de Rnote, pour l'original comme pour mes changements : voir [LICENSE](LICENSE). Tous les changements par rapport à la 0.14.2 sont dans les commits qui suivent celui de la version. L'auteur, la licence et l'absence de garantie se lisent aussi dans l'appli, par « À propos de Rnote » dans le menu.

Icônes `marge-*` : d'après [Tabler Icons](https://github.com/tabler/tabler-icons), par Paweł Kuna, licence MIT.

---

Le texte d'accueil de Rnote, par son auteur, est dans [README-rnote.md](README-rnote.md).
