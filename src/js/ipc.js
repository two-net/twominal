// Thin wrappers over the Tauri globals (`withGlobalTauri`; there is no bundler): the platform
// layer, the only module that reaches the backend and the page's own window (§6, POR-02).
//
// Interface: MAC, invoke, Channel, listenHere, listenAll, setWindowTitle, closeWindow,
// destroyWindow, onCloseRequested.

// Tests load the modules that need `MAC` in Node, which has no window.
const tauri = globalThis.window && window.__TAURI__;

/**
 * Whether the page runs on a Mac, where ⌘ makes the app's shortcuts and Option types characters.
 * On Linux and Windows, Ctrl with Shift does, Ctrl alone goes to the terminal, and Alt is Meta.
 */
export const MAC = /^Mac/.test(globalThis.navigator?.platform ?? "MacIntel");

export const invoke = (command, args) => tauri.core.invoke(command, args);

export const Channel = tauri?.core.Channel;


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
