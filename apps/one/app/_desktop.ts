import { defineDesktop } from 'one/desktop'

export default defineDesktop({
  commands: {
    // Keep remaps and held-key cycling in the workspace keyboard dispatcher.
    openSettings: { label: 'Settings…' },
    newTask: { label: 'New Task' },
    newTaskIn: { label: 'New Task in…' },
    newProject: { label: 'New Project…' },
    runProjectScript: { label: 'Run Project Script…' },
    palette: { label: 'Command Palette…' },
    sidebar: { label: 'Toggle Sidebar' },
    rightPanel: { label: 'Toggle Right Panel' },
    gitPanel: { label: 'Toggle Git Panel' },
    focusComposer: { label: 'Focus Composer' },
    focusTerminal: { label: 'Focus Terminal' },
    modelPicker: { label: 'Toggle Model Picker' },
    branchPicker: { label: 'Toggle Branch Picker' },
    modePicker: { label: 'Toggle Mode Picker' },
    workspacePicker: { label: 'Toggle Workspace' },
    usagePanel: { label: 'Toggle Usage Panel' },
    closeSurface: { label: 'Close Window', shortcut: 'Mod+W' },
    minimize: { role: 'minimize' },
    zoom: { role: 'zoom' },
    fullScreen: { role: 'toggleFullScreen', label: 'Toggle Full Screen' },
  },
  menu: [
    { label: 'Workspace Commands', items: ['openSettings'] },
    { label: 'File', items: ['newTask', 'newTaskIn', 'newProject', 'runProjectScript'] },
    {
      label: 'View',
      items: [
        'palette',
        '-',
        'sidebar',
        'rightPanel',
        'gitPanel',
        'focusComposer',
        'focusTerminal',
        'modelPicker',
        'branchPicker',
        'modePicker',
        'workspacePicker',
        'usagePanel',
      ],
    },
    { label: 'Window', items: ['minimize', 'zoom', '-', 'fullScreen', '-', 'closeSurface'] },
  ],
  windows: {
    main: {
      route: '/',
      title: 'Goddard',
      size: [1380, 880],
      minSize: [980, 680],
      restore: true,
      hideMenu: ['Workspace Commands'],
    },
  },
})
