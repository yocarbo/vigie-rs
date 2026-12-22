#!/bin/sh
# Qt WebEngine de Vigie déjà compilé (outils/qtwebengine.sh), publié sur GitHub dans la pré-release
# « qtwebengine-<version>-qt<Qt du système>-vaapi-pipewire-r4 » : téléchargé dans qtwebengine/ au lieu
# d'être recompilé, par ./vigie-rs et pour les archives de release. Échoue s'il n'y en a pas pour ce Qt.
#   sh outils/qtwebengine-get.sh <version de Qt du système, 6.10.2 par exemple>
# Le moteur tient au Qt contre lequel il est compilé (API privées) : un autre Qt, un autre moteur.
# Avec --want : le contenu attendu de qtwebengine/version, sans rien télécharger. Avec --tag : le tag de la pré-release, si qtwebengine/ est bien celui attendu (pour la publier,
# outils/qtwebengine-publish.sh).
set -eu
# Version de Qt WebEngine (celles de download.qt.io/official_releases/qtwebengine ; l'empreinte de
# ses sources est dans outils/qtwebengine.sh). r4 : les modifications de Chromium, voir ce script.
engine=6.140.1
want="$engine, Qt $1, VA-API, PipeWire, r4"
[ "${2:-}" = --want ] && { echo "$want"; exit 0; }
# Les options et la révision (rN, changée avec les
# modifications de Chromium ou une publication ratée) y sont aussi : une release immuable ne rend pas
# son tag, même supprimée.
tag=qtwebengine-$engine-qt$1-vaapi-pipewire-r4
if [ "${2:-}" = --tag ]; then
  [ "$(cat qtwebengine/version 2>/dev/null)" = "$want" ] || { echo "qtwebengine/ n'est pas $want."; exit 1; }
  echo "$tag"
  exit 0
fi
url=https://github.com/yocarbo/vigie-rs/releases/download/$tag/qtwebengine-linux-x86_64.tar.gz
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/q.tar.gz" "$url" && curl -fsSL -o "$tmp/q.sha256" "$url.sha256" \
  || { echo "Pas de Qt WebEngine de Vigie publié pour $1 ($tag)."; exit 1; }
[ "$(cut -d' ' -f1 "$tmp/q.sha256")" = "$(sha256sum "$tmp/q.tar.gz" | cut -d' ' -f1)" ] \
  || { echo "$tag : empreinte SHA-256 fausse."; exit 1; }
tar xzf "$tmp/q.tar.gz" -C "$tmp"
[ "$(cat "$tmp/qtwebengine/version")" = "$want" ] \
  || { echo "$tag : $(cat "$tmp/qtwebengine/version") au lieu de $want."; exit 1; }
rm -rf qtwebengine
mv "$tmp/qtwebengine" qtwebengine
echo "Qt WebEngine $want téléchargé dans qtwebengine/"
