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
3. `palette.json` / `voxpad_palette.json` in the working directory
4. the same filenames next to the executable
5. `~/.config/voxpad/palette.json` (or `$XDG_CONFIG_HOME/voxpad/palette.json`)

If no file is found it uses the built-in demo palette. If a file exists but is invalid, the Problems panel lists every issue instead of silently falling back. In the editor, the **Choose…** button next to the palette path opens a small file browser; **Load palette** applies the path you typed.

```sh
voxpad --palette /path/to/voxpad_palette.json
```
