// The page's whole view of the editor: these calls and nothing of Node.
const { contextBridge, ipcRenderer } = require('electron')

const call = (channel) => (...args) => ipcRenderer.invoke(channel, ...args)
const listen = (channel) => (listener) =>
  ipcRenderer.on(channel, (_event, ...args) => listener(...args))

contextBridge.exposeInMainWorld('editor', {
  // Each resolves with JSON from the editor, or null when the call came too
  // late: an open superseded by another, or a change of a photo another has
  // replaced. Each change names the photo by its key (`photo.key`) and its
  // answer carries the `revision` that the frame showing it carries back.
  open: call('open'),
  set: call('set'),
  reset: call('reset'),
  curveInsert: call('curve-insert'),
  curveMove: call('curve-move'),
  curveRemove: call('curve-remove'),
  curveReset: call('curve-reset'),
  // A drag let go: its changes become one History step.
  release: call('release'),
  undo: call('undo'),
  redo: call('redo'),
  // Saves photo `photo`; resolves with the session's history, or null when
  // no file was chosen.
  saveEdit: call('save-edit'),
  export: call('export'),
  setView: (maxEdge) => ipcRenderer.send('view', maxEdge),
  onRendered: listen('rendered'),
  onOpened: listen('opened'),
  // The scripted run that takes the example's measures and screenshots.
  onProbe: listen('probe'),
  probe: call('probe'),
})
