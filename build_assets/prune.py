# SPDX-License-Identifier: GPL-3.0-or-later
"""Убрать из сборки Qt то, что менеджеру модов не нужно (3D, QML-контролы, мультимедиа, DevTools и т. д.)."""
import fnmatch
import os
import shutil
import sys

root = os.path.join(sys.argv[1], "_internal", "PyQt6", "Qt6")
removed = 0


def rm(path):
    global removed
    if os.path.isdir(path):
        for dp, _, fs in os.walk(path):
            removed += sum(os.path.getsize(os.path.join(dp, f)) for f in fs)
        shutil.rmtree(path, ignore_errors=True)
    elif os.path.isfile(path):
        removed += os.path.getsize(path)
        os.remove(path)


DLL_DROP = ["Qt6Quick3D*", "Qt6QuickControls2*", "Qt6QuickDialogs2*", "Qt6QuickTemplates2*", "Qt63D*", "Qt6Multimedia*",
            "Qt6Charts*", "Qt6DataVisualization*", "Qt6Bluetooth*", "Qt6Nfc*", "Qt6Sensors*", "Qt6SerialPort*", "Qt6Sql*",
            "Qt6Test*", "Qt6Designer*", "Qt6Help*", "Qt6SpatialAudio*", "Qt6TextToSpeech*", "Qt6RemoteObjects*",
            "Qt6Location*", "Qt6Graphs*", "Qt6Lottie*", "Qt6VirtualKeyboard*", "Qt6Scxml*", "Qt6StateMachine*",
            "Qt6ShaderTools*", "Qt6QuickTimeline*", "Qt6QuickParticles*", "Qt6QuickShapes*", "Qt6QuickEffects*",
            "Qt6QuickVectorImage*", "Qt6WebSockets*", "Qt6Pdf*", "Qt6Svg*Widgets*"]
bindir = os.path.join(root, "bin")
for f in os.listdir(bindir):
    if any(fnmatch.fnmatch(f, p) for p in DLL_DROP):
        rm(os.path.join(bindir, f))

rm(os.path.join(root, "qml"))  # QML-модули: окно на виджетах, они не нужны
res = os.path.join(root, "resources")
for f in os.listdir(res):
    if f.endswith(".debug.pak") or f.endswith(".debug.bin") or f.startswith("qtwebengine_devtools_resources"):
        rm(os.path.join(res, f))
loc = os.path.join(root, "translations", "qtwebengine_locales")
if os.path.isdir(loc):
    for f in os.listdir(loc):
        if f not in ("ru.pak", "en-US.pak", "uk.pak", "de.pak", "fr.pak", "es.pak", "pl.pak", "pt-BR.pak", "zh-CN.pak"):
            rm(os.path.join(loc, f))
plug = os.path.join(root, "plugins")
for sub in ("multimedia", "sqldrivers", "position", "sensors", "texttospeech", "designer", "qmltooling", "canbus",
            "virtualkeyboard", "renderers", "sceneparsers", "geometryloaders", "assetimporters", "qmllint", "help"):
    rm(os.path.join(plug, sub))
print(f"pruned {removed / 1048576:.0f} MB")
