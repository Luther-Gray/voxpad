# voxpad
Slim tool that's dedicated to this one thing. It doesn't render or use ray tracing, but you can turn on per voxel lighting. Doesn't have complicated tools.

Tools: 
  A voxel brush (With Shift-Line Function)
  voxel eraser
  shape tool
  line tool
  extrude
  eye drop
  sculpt tool (Clay Strips, Bisect, Smooth, Crease, Grab, Flatten)
  paint tool
  select tool with fuzzy selection.
  mask tool with fuzzy selection

Mirror Modifier
Mini-Viewport

Gizmo in top right so you know where forward and back is.

A layers, "material" and color palette selector.

## Loading a palette

voxpad looks for the game's exported palette in this order:

1. `$VOXPAD_PALETTE`
2. `--palette PATH` (or `-p PATH`) on the command line
3. the last palette you used (from `~/.config/voxpad/recent.ron`)
4. any palette in `~/.config/voxpad/palettes/`
5. `palette.json` / `voxpad_palette.json` in the working directory or next to the executable

If no file is found it uses the built-in demo palette. If a file exists but is invalid, the Problems panel lists every issue instead of silently falling back.

The Files dock is the dynamic chooser:

- **…** next to the project path opens a project browser with **Load** and **Save as…**
- **…** next to the palette path opens the palette browser
- **…** next to the pack path opens an export browser
- **Recent** lists the last projects; **Library** lists palettes copied into `~/.config/voxpad/palettes`
- choosing a palette copies it into the library (identical files share a copy; different content gets a short hash suffix, so nothing is clobbered)

The browser is in-app and dependency-free. Projects/palettes are remembered in `~/.config/voxpad/recent.ron`; these files are editor-local and never part of a `.voxpad` project or a VXSP pack.

```sh
voxpad --palette /path/to/voxpad_palette.json
```
