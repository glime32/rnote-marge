#!/bin/sh
# Met des lignes, une marge et un espace en haut et en bas dans le modèle de feuille de Rnote. Rnote fermé.
#   sh tools/marge.sh             feuille noire, marge de 2,5 cm
#   sh tools/marge.sh --retirer   enlève seulement la marge
# Une feuille déjà ouverte le prend par Réglages du document, « Restaurer le modèle ».
set -eu
cle="com.github.flxzt.rnote document-config-preset"
pidof rnote rnote-marge > /dev/null && { echo "Ferme Rnote d'abord." >&2; exit 1; }
# gsettings rend le texte entre apostrophes, sans apostrophe dedans
avant=$(gsettings get $cle | sed "s/^'//; s/'$//")
[ -n "$avant" ] || avant='{}'
case ${1:-} in
--retirer) filtre='.background.paper_ruling = null' ;;
'') filtre='.background += {
	color: {r: 0, g: 0, b: 0, a: 1}, pattern: "lines", pattern_size: [32, 32], pattern_color: {r: 0.26, g: 0.26, b: 0.26, a: 1},
	paper_ruling: {margin: 96, header: 106.667, footer: 87.85, line_width: 0.667, margin_color: {r: 0.75, g: 0.11, b: 0.16, a: 1}}}
	| .layout = "continuous_vertical"' ;;
*) sed -n '2,5p' "$0"; exit 1 ;;
esac
gsettings set $cle "$(printf '%s' "$avant" | jq -c "$filtre")"
echo "Fait. Les nouvelles feuilles le prennent."
