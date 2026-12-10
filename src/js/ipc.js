// Thin wrappers over the Tauri globals (`withGlobalTauri`; there is no bundler): the platform
// layer, the only module that reaches the backend and the page's own window (§6, POR-02).
//
// Interface: invoke, Channel, listenHere, listenAll, setWindowTitle, closeWindow, destroyWindow,
// onCloseRequested.

const tauri = window.__TAURI__;

export const invoke = (command, args) => tauri.core.invoke(command, args);

export const Channel = tauri.core.Channel;


/** Listens for events sent to this window only. A global listener would also hear events
 * meant for other windows. */
export const listenHere = (event, handler) => tauri.webviewWindow.getCurrentWebviewWindow().listen(event, handler);

/** Listens for app-wide broadcasts such as settings changes. */
export const listenAll = (event, handler) => tauri.event.listen(event, handler);

const thisWindow = () => tauri.window.getCurrentWindow();

/** Sets the title of the window the page is in. */
export const setWindowTitle = (title) => thisWindow().setTitle(title);

/** Closes the page's window as the user would, which `onCloseRequested` hears first. */
export const closeWindow = () => thisWindow().close();

/** Closes the page's window at once, without asking `onCloseRequested`. */
export const destroyWindow = () => thisWindow().destroy();

/** Calls `handler` with each request to close the page's window; it may `preventDefault()`. */
export const onCloseRequested = (handler) => thisWindow().onCloseRequested(handler);
