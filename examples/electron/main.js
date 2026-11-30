// The Electron main process: the window, and the editor's Node addon, which
// lives here. The page asks for edits over IPC and gets frames back the same
// way; rendering itself runs on the addon's own thread.
const { app, BrowserWindow, dialog, ipcMain } = require('electron')
const fs = require('node:fs')
const path = require('node:path')

const addonPath = path.join(__dirname, 'native', 'rawmakase.node')
const { Addon } = require(addonPath)

const flag = (name) =>
  process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3)
// `--photo=<file>` opens a photo at launch; `--probe=<folder>` runs the scripted
// measures and screenshots into it and quits.
const photoAtLaunch = flag('photo')
const probeFolder = flag('probe')

const now = () => performance.timeOrigin + performance.now()

let win
let editor

// Where this app keeps RAWmakase's data: values it chooses and hands to the
// library, not variables in the environment. A cache entry belongs to the build
// of the addon that made it.
function folders() {
  const home = app.getPath('userData')
  const built = fs.statSync(addonPath)
  return {
    dataDir: path.join(home, 'data'),
    cacheDir: path.join(home, 'cache'),
    buildId: `${built.size}-${Math.round(built.mtimeMs)}`,
    // Where DirectX 12's shader compiler would ship, beside the addon: the
    // executable's folder is Electron's own.
    dxcDir: path.dirname(addonPath),
    // `--cpu` renders on the CPU, for the measures.
    gpu: !process.argv.includes('--cpu'),
  }
}

// When each change reached this process, by the revision it answered with,
// for the measures.
const received = new Map()

function onRendered({ pixels, ...frame }) {
  if (!win || win.isDestroyed()) return
  frame.receivedAt = received.get(frame.revision)
  frame.renderedAt = now()
  for (const revision of received.keys()) if (revision < frame.revision) received.delete(revision)
  win.webContents.send('rendered', frame, pixels)
}

// A call that came too late is `Cancelled`: an open superseded by a later
// one, or a change, save or export of a photo another has replaced. It changed
// nothing, and the page hears nothing of it: it gets null.
function tooLate(error) {
  if (error?.code === 'Cancelled') return null
  throw error
}

async function open(file) {
  const state = await editor.open(file)
  win.setTitle(`${path.basename(file)} — RAWmakase Electron example`)
  return state
}

function handle(channel, handler) {
  ipcMain.handle(channel, async (_event, ...args) => {
    try {
      return await handler(...args)
    } catch (error) {
      return tooLate(error)
    }
  })
}

// A change of the photo the page names: the editor's answer, after noting
// when the change arrived under the revision it answered with.
function change(call) {
  const at = now()
  const answer = call()
  const { revision } = JSON.parse(answer)
  if (revision !== undefined) received.set(revision, at)
  return answer
}

function wire() {
  handle('open', async () => {
    const { canceled, filePaths } = await dialog.showOpenDialog(win, {
      title: 'Open a photo',
      properties: ['openFile'],
    })
    return canceled ? null : open(filePaths[0])
  })
  // `photo` is the key of the photo the page shows, which every change names.
  handle('set', (photo, name, value, held) =>
    change(() => editor.setParameter(photo, name, value, held)),
  )
  handle('reset', (photo, name) => change(() => editor.resetParameter(photo, name)))
  handle('curve-insert', (photo, x, y) => change(() => editor.curveInsert(photo, x, y)))
  handle('curve-move', (photo, index, x, y, held) =>
    change(() => editor.curveMove(photo, index, x, y, held)),
  )
  handle('curve-remove', (photo, index) => change(() => editor.curveRemove(photo, index)))
  handle('curve-reset', (photo) => change(() => editor.curveReset(photo)))
  handle('release', (photo) => editor.release(photo))
  handle('undo', (photo) => change(() => editor.undo(photo)))
  handle('redo', (photo) => change(() => editor.redo(photo)))
  // `photo` is the photo shown when Save was pressed: a photo that replaced
  // it meanwhile is not saved in its place.
  handle('save-edit', async (photo) => {
    let file = probeFolder && path.resolve(probeFolder, 'edit.json')
    if (!file) {
      const chosen = await dialog.showSaveDialog(win, {
        title: 'Save Edit',
        defaultPath: 'edit.json',
        filters: [{ name: 'RAWmakase recipe', extensions: ['json'] }],
      })
      if (chosen.canceled) return null
      file = chosen.filePath
    }
    return editor.saveEdit(file, photo)
  })
  // `photo`, as for a save: the photo shown when Export was pressed.
  handle('export', async (photo) => {
    let file = probeFolder && path.resolve(probeFolder, 'export.jpg')
    if (!file) {
      const chosen = await dialog.showSaveDialog(win, {
        title: 'Export',
        defaultPath: 'export.jpg',
        filters: [
          { name: 'JPEG', extensions: ['jpg'] },
          { name: '16-bit TIFF', extensions: ['tif'] },
          { name: 'PNG', extensions: ['png'] },
        ],
      })
      if (chosen.canceled) return null
      file = chosen.filePath
    }
    const note = await editor.export(file, photo)
    return { file, note }
  })
  ipcMain.on('view', (_event, maxEdge) => editor.setView(maxEdge))
  // The probe's steps that need this process: the photo named at launch, a
  // screenshot, its report.
  handle('probe', async (step, payload) => {
    if (!probeFolder) return null
    fs.mkdirSync(probeFolder, { recursive: true })
    if (step === 'open') {
      return open(path.resolve(photoAtLaunch))
    } else if (step === 'shot') {
      const image = await win.webContents.capturePage()
      fs.writeFileSync(path.join(probeFolder, `${payload}.png`), image.toPNG())
    } else if (step === 'report') {
      fs.writeFileSync(path.join(probeFolder, 'measures.json'), JSON.stringify(payload, null, 2))
      app.quit()
    }
  })
}

app.whenReady().then(async () => {
  editor = new Addon(folders(), onRendered)
  wire()
  win = new BrowserWindow({
    width: 1280,
    height: 800,
    minWidth: 900,
    minHeight: 600,
    backgroundColor: '#1b1b1d',
    title: 'RAWmakase Electron example',
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
    },
  })
  win.removeMenu()
  // The page is this app's own files and stays that.
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }))
  win.webContents.on('will-navigate', (event) => event.preventDefault())
  await win.loadFile(path.join(__dirname, 'renderer', 'index.html'))
  if (probeFolder) {
    win.webContents.send('probe')
  } else if (photoAtLaunch) {
    try {
      // Null when a photo opened from the page meanwhile superseded it.
      const state = await open(path.resolve(photoAtLaunch)).catch(tooLate)
      if (state) win.webContents.send('opened', state)
    } catch (error) {
      dialog.showErrorBox('Could not open the photo', error.message)
    }
  }
})

app.on('window-all-closed', () => app.quit())
