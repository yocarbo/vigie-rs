#!/bin/sh
# Qt WebEngine de Vigie, avec VA-API (vidéo décodée par la carte graphique, dont le H.265 des caméras)
# et PipeWire (partage d'écran sous Wayland).
# Celui d'Ubuntu n'a ni l'un ni l'autre, et ne reçoit plus les correctifs de sécurité de Chromium :
# on compile celui de Qt (sources de download.qt.io, version dans outils/qtwebengine-get.sh), fait
# pour les Qt plus anciens, contre le Qt du système.
# Dans le conteneur (image vigie-rs-dev : même Ubuntu, même Qt que l'hôte), appelé par ./vigie-rs ;
# plusieurs heures, une quinzaine de Go dans /build. Résultat dans qtwebengine/, à côté de Vigie :
# lib/, libexec/QtWebEngineProcess, resources/, translations/, qml/ (Vigie les préfère au système).
#   sh outils/qtwebengine.sh <uid> <gid>
set -eu
owner=${1:-0}:${2:-0}
repo=$PWD
work=/build
md5=eed8a88df2d4054f6aa9c395e6e41859 # de qtwebengine-everywhere-src-<version>.tar.xz (md5sums.txt, à côté)
qt=$(dpkg-query -W -f '${Version}' libqt6webenginecore6 | cut -d+ -f1)
engine=$(sh outils/qtwebengine-get.sh "$qt" --want | cut -d, -f1)
# Une tâche par 3 Go de mémoire libre : certains fichiers de Chromium en prennent autant, et au-delà
# le compilateur est tué (« Killed signal terminated program cc1plus »).
jobs=${JOBS:-$(awk '/MemAvailable/ { j = int($2 / 3145728); print j < 1 ? 1 : j }' /proc/meminfo)}

# Dépendances de compilation : celles du paquet d'Ubuntu, et ce que demandent VA-API et PipeWire.
sed -i 's/^Types: deb$/Types: deb deb-src/' /etc/apt/sources.list.d/ubuntu.sources
apt-get update -qq
apt-get build-dep -y -qq qt6-webengine >/dev/null
apt-get install -y -qq --no-install-recommends libva-dev libgbm-dev patchelf xz-utils python3-html5lib \
  libpipewire-0.3-dev libepoxy-dev libdrm-dev >/dev/null # PipeWire : third_party/webrtc/modules/portal
# Sources de Qt (pas d'empreinte SHA-256 publiée : MD5, téléchargé en HTTPS).
mkdir -p $work
cd $work
src=qtwebengine-everywhere-src-$engine
if [ ! -d $src ]; then
  curl -fSL -o $src.tar.xz https://download.qt.io/official_releases/qtwebengine/${engine%.*}/$engine/src/$src.tar.xz
  echo "$md5  $src.tar.xz" | md5sum -c -
  tar xJf $src.tar.xz
  rm $src.tar.xz
fi
cd $src
build=$work/build-$engine-qt$qt

# Première modification de Chromium : Vigie ne bloque jamais la mise en veille. Sinon, Chromium la bloque tant
# qu'un son joue ou qu'une vidéo est visible (le direct d'une caméra, par exemple).
blocker=src/3rdparty/chromium/services/device/wake_lock/power_save_blocker/power_save_blocker_linux.cc
grep -q 'return false && !base::CommandLine' $blocker \
  || sed -i 's/^  return !base::CommandLine::ForCurrentProcess()->HasSwitch($/  return false \&\& !base::CommandLine::ForCurrentProcess()->HasSwitch(/' $blocker
grep -q 'return false && !base::CommandLine' $blocker || { echo "$blocker : veille non débloquée"; exit 1; }
# Deuxième : le partage d'écran (PipeWire) sans EGL. Pour lire les images en DMA-BUF, la capture
# de WebRTC ouvre son propre EGL ; dans Chrome, elle tourne à part du processeur graphique, mais
# Qt WebEngine fait tout tourner dans le même processus : son EGL y perd alors le sien (« eglCreateSync
# failed », contexte perdu), et Vigie plante. Sans lui, PipeWire passe les images en mémoire partagée.
dmabuf=src/3rdparty/chromium/third_party/webrtc/modules/desktop_capture/linux/wayland/egl_dmabuf.cc
if ! grep -q 'return;  // vigie' $dmabuf; then
  sed -i 's/^EglDmaBuf::EglDmaBuf() {$/&\n  return;  \/\/ vigie: no EGL here, it breaks the in-process GPU of Qt WebEngine/' $dmabuf
fi
grep -q 'return;  // vigie' $dmabuf || { echo "$dmabuf : EGL de la capture non retiré"; exit 1; }
# Troisième : écrans et fenêtres. Qt WebEngine passe toujours par le capteur « écran », qui ne propose
# que les écrans au portail ; Chrome en prend un autre, pour les deux.
screen=src/3rdparty/chromium/third_party/webrtc/modules/desktop_capture/screen_capturer_linux.cc
if ! grep -q 'kAnyScreenContent);  // vigie' $screen; then
  sed -i 's/^\( *\)CaptureType::kScreen);$/\1CaptureType::kAnyScreenContent);  \/\/ vigie: screens and windows/' $screen
fi
grep -q 'kAnyScreenContent);  // vigie' $screen || { echo "$screen : fenêtres non proposées"; exit 1; }
# Quatrième : les interfaces de Docker ne comptent pas. À chaque adresse qui apparaît ou disparaît
# (l'IPv6 locale d'un conteneur qui démarre, d'un pont), Chromium croit le réseau changé et coupe
# toutes les requêtes en cours : Gmail finit par afficher « Aucune connexion ».
tracker=src/3rdparty/chromium/net/base/address_tracker_linux.cc
if ! grep -q 'return true;  // vigie' $tracker; then
  sed -i -e '/^  if (ignored_interfaces_.empty())$/{N;d}' \
    -e 's/^  std::string interface_name = get_interface_name_(interface_index);$/&\n  if (interface_name.starts_with("veth") || interface_name.starts_with("br-") ||\n      interface_name.starts_with("docker"))\n    return true;  \/\/ vigie: Docker interfaces are not network changes/' $tracker
fi
grep -q 'return true;  // vigie' $tracker && ! grep -q 'ignored_interfaces_.empty()' $tracker \
  || { echo "$tracker : interfaces de Docker non ignorées"; exit 1; }
# Options : celles d'Ubuntu (codecs propriétaires, Kerberos), plus VA-API, que Qt n'active qu'avec
# sa propre libvpx, et PipeWire : sous Wayland, Chromium ne partage l'écran que par lui (le bureau
# demande alors quel écran ou quelle fenêtre). Le reste (bibliothèques du système ou intégrées) est
# laissé au choix de Qt ; sans Qt PDF, dont Vigie ne se sert pas.
# Chromium se compile dans un second ninja, qui lance sinon une tâche par processeur : son -j vient
# de NINJAFLAGS, lu à la configuration, et se corrige ici à la reprise (ninja repart où il en était).
export NINJAFLAGS=-j$jobs
[ -f $build/build.ninja ] && sed -i -E "s#(/ninja )(-j[0-9]+ )?(-v )?-C #\1-j$jobs \3-C #" $build/build.ninja
mkdir -p $build
cd $build
# qt-cmake-private (Ninja, chaîne de compilation de Qt) appelé directement : le qt-configure-module
# d'Ubuntu le cherche dans un dossier qui n'existe pas.
/usr/lib/qt6/libexec/qt-cmake-private $work/$src -DCMAKE_BUILD_TYPE=Release \
  -DFEATURE_qtpdf_build=OFF -DFEATURE_webengine_proprietary_codecs=ON -DFEATURE_webengine_kerberos=ON \
  -DFEATURE_webengine_system_libvpx=OFF -DFEATURE_webengine_vaapi=ON -DFEATURE_webengine_webrtc_pipewire=ON
for f in vaapi webrtc_pipewire; do
  grep -q "FEATURE_webengine_$f:BOOL=ON" CMakeCache.txt || { echo "$f non activé à la configuration"; exit 1; }
done
cmake --build . --parallel $jobs

# Fichiers d'exécution, rangés pour Vigie (installés dans les dossiers du Qt du système).
stage=$work/stage
rm -rf $stage
DESTDIR=$stage cmake --install . >/dev/null
out=$work/qtwebengine
rm -rf $out
mkdir -p $out/lib $out/libexec $out/translations
cp -a $stage/usr/lib/x86_64-linux-gnu/libQt6WebEngine*.so.6* $out/lib/
cp -a $stage/usr/lib/qt6/libexec/QtWebEngineProcess $out/libexec/
cp -a $stage/usr/share/qt6/resources $out/resources
cp -a $stage/usr/share/qt6/translations/qtwebengine_locales $out/translations/
cp -a $stage/usr/lib/x86_64-linux-gnu/qt6/qml $out/qml
cp -a $work/$src/LICENSES $out/LICENSES
# Sans symboles, comme les paquets d'Ubuntu (90 Mo de moins).
find $out/lib $out/qml $out/libexec -type f \( -name '*.so*' -o -name QtWebEngineProcess \) -exec strip --strip-unneeded {} +
# Chacun cherche d'abord les bibliothèques d'ici, pas celles du système.
patchelf --set-rpath '$ORIGIN/../lib' $out/libexec/QtWebEngineProcess
for f in $(find $out/lib $out/qml -name '*.so*' -type f); do
  patchelf --set-rpath "\$ORIGIN/$(realpath --relative-to="$(dirname "$f")" $out/lib)" "$f"
done
sh "$repo/outils/qtwebengine-get.sh" "$qt" --want >$out/version

rm -rf "$repo/qtwebengine"
cp -a $out "$repo/qtwebengine"
chown -R $owner "$repo/qtwebengine"
echo "Qt WebEngine $(cat $out/version) dans qtwebengine/"
