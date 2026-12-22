// Fenêtre ouverte par un service dans l'app (connexion OAuth, appel…), avec sa session et window.opener.
import QtQuick
import QtQuick.Controls
import QtWebEngine
import Vigie

ApplicationWindow {
    id: win
    required property var app
    required property var service
    required property WebEngineProfile profile
    property alias web: web

    width: 1000
    height: 720
    visible: true
    title: web.title || service.name
    // Fenêtre à part entière, pas rattachée à la principale : sinon Qt tient celle-ci pour active
    // aussi, et les deux Ctrl+W, ambigus, ne font plus rien.
    transientParent: null

    WebEngineView {
        id: web
        anchors.fill: parent
        profile: win.profile
        audioMuted: win.app.muted || !!win.service.mute_sound
        settings.javascriptCanAccessClipboard: true // écrire seulement, comme dans ServiceView
        settings.screenCaptureEnabled: true
        onWindowCloseRequested: win.close()
        onPermissionRequested: permission => win.app.askPermission(win.service, permission, win)
        onNewWindowRequested: request => win.app.newWindow(win.service, win.profile, request)
        property var webAuthWindow: null
        onWebAuthUxRequested: request => win.app.webAuth(web, request)
        onSelectClientCertificate: selection => win.app.selectCertificate(win.service, selection)
        onJavaScriptConsoleMessage: (level, message) => {
            win.app.webAuthMessage(web, message)
            if (win.app.logConsole)
                console.log(`[${win.service.name}] console : ${message}`)
        }
        onNavigationRequested: request => {
            const rejected = request.isMainFrame && win.app.googlePage(win.service, request.url, web)
            if (win.app.logConsole && request.isMainFrame)
                console.log(`[${win.service.name}] fenêtre : navigation ${rejected ? "relancée (Google)" : "acceptée"} ${String(request.url).split(/[?#]/)[0]}`)
            if (rejected)
                request.reject()
        }
        onRenderProcessTerminated: (status, code) => console.log(`[${win.service.name}] fenêtre : processus de la page arrêté (${status}, ${code})`)
        onLoadingChanged: info => {
            if (win.app.logConsole)
                console.log(`[${win.service.name}] fenêtre : ${["début", "arrêt", "page", "échec"][info.status]} ${String(info.url).split(/[?#]/)[0]}`
                    + (info.status === WebEngineLoadingInfo.LoadFailedStatus ? ` (erreur ${info.errorCode} ${info.errorString})` : ""))
            if (info.status === WebEngineLoadingInfo.LoadSucceededStatus)
                win.app.googlePageLoaded(win.service, web, info.url)
        }
        onFullScreenRequested: request => {
            request.accept()
            win.visibility = request.toggleOn ? Window.FullScreen : Window.Windowed
        }
    }

    Shortcut {
        sequences: [StandardKey.Close]
        onActivated: win.close()
    }

    onClosing: {
        app.googlePageLoaded(service, web, "")
        destroy()
    }
}
