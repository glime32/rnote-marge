#!/bin/sh
# Compile cette version de Rnote et la pose pour l'utilisateur seulement, à côté du Rnote du système.
#   sh tools/construire.sh            compile puis pose ~/.local/bin/rnote-marge
#   sh tools/construire.sh --compiler compile seulement
#   sh tools/construire.sh --retirer  enlève ~/.local/bin/rnote-marge
# La première compilation est longue (environ 490 crates à télécharger).
set -eu
cd "$(dirname "$0")/.."

bin=$HOME/.local/bin/rnote-marge

if [ "${1:-}" = --retirer ]; then
	rm -f "$bin"
	echo "Retiré."
	exit 0
fi

export C_APP_NAME=rnote
export C_APP_NAME_CAPITALIZED='Rnote marge'
export C_APP_ID=com.github.flxzt.rnote
export C_APP_IDPATH=/com/github/flxzt/rnote/
C_APP_VERSION=$(sed -n "s/^project('rnote'[^)]*, version: '\([^']*\)'.*/\1/p" meson.build)
export C_APP_VERSION
export C_APP_VERSION_SUFFIX=-marge
C_APP_AUTHOR_NAME=$(sed -n "s/^app_author_name = '\(.*\)'/\1/p" meson.build)
export C_APP_AUTHOR_NAME
C_APP_AUTHORS=$(cat AUTHORS)
export C_APP_AUTHORS
export C_APP_WEBSITE=https://rnote.flxzt.net
export C_APP_REPO_URL=https://github.com/glime32/rnote-marge
export C_APP_ISSUES_URL=https://github.com/glime32/rnote-marge/issues
export C_APP_SUPPORT_URL=https://github.com/glime32/rnote-marge/issues
export C_APP_DONATE_URL=https://rnote.flxzt.net/donate/
export C_PROFILE=default
export C_GETTEXT_PACKAGE=rnote
export C_DATADIR=/usr/share
export C_LIBDIR=/usr/lib
export C_LOCALEDIR=/usr/share/locale

awk '{
	while (match($0, /@[A-Z_]+@/)) {
		cle = substr($0, RSTART + 1, RLENGTH - 2)
		if (!(("C_" cle) in ENVIRON)) { print "valeur manquante : " cle > "/dev/stderr"; exit 1 }
		v = ENVIRON["C_" cle]
		gsub(/\\/, "\\\\", v); gsub(/"/, "\\\"", v); gsub(/\n/, "\\n", v)
		$0 = substr($0, 1, RSTART - 1) "\"" v "\"" substr($0, RSTART + RLENGTH)
	}
	print
}' crates/rnote-ui/src/config.rs.in > crates/rnote-ui/src/config.rs

CARGO_PROFILE_RELEASE_LTO=false \
CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
CARGO_PROFILE_RELEASE_DEBUG=false \
CARGO_PROFILE_RELEASE_INCREMENTAL=true \
	nice -n 19 cargo build --release --locked -p rnote
[ "${1:-}" = --compiler ] && { echo "Compilé, pas installé : target/release/rnote."; exit 0; }

install -Dm755 target/release/rnote "$bin"
echo "Installé : $bin."
