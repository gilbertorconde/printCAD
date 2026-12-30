# Sketcher file commands: notes and examples

Each `## id` section adds its paragraphs to that command as notes, a
`See also:` line as related commands and each `### title` with its `lua`
block as an example, which runs in the tests and must end in `assert`s. A
section naming several commands goes to each of them, before their own.
The command reference in `docs/SCRIPTING.md` is generated from them.

## sketch.import_dxf

Left out, `scale` follows the drawing's own unit: a drawing in inches comes in
at 25.4 mm a unit. A drawing that names no unit comes in at 1 mm a unit.

It is placed as `sketch.new` places a sketch: without `body` it goes in the
selected body, else a new one. It is named after the file unless `name` says
otherwise.

A file that cannot be read or parsed is refused, and so is a drawing with no
curves.

See also: `sketch.new`, `sketch.repair`

## sketch.import_svg

Paths, lines, polylines, polygons, rectangles, circles and ellipses become
native sketch curves. Cubic and quadratic Béziers become exact B-splines,
one per segment, not sampled polylines. Ends that meet share a point, including
the existing sketch's endpoints; interior spline controls stay independent.

Without `scale`, the root's absolute `width`, `height` and `viewBox` set the
millimetres per user unit, respecting `preserveAspectRatio`. With no usable
page size, or without a `viewBox`, one user unit is one CSS pixel, 25.4/96 mm.
`scale` overrides this; `width` instead sets the drawing's bounds to that
many millimetres wide. Give only one of them. Both must be positive and finite.

SVG's downward Y axis is flipped. The root's user-space origin stays the
sketch origin: the `viewBox` minimum and its page alignment are not subtracted.
An ordinary top-left-origin drawing therefore lies below sketch X. `center`
moves the bounds' middle onto the origin; `x` and `y` shift it afterwards.
A file written by `sketch.export_svg` comes back where it was.

With `sketch`, curves go into that sketch. Otherwise, with no new-sketch
placing arguments, they go into the sketch being edited, if there is one.
Otherwise a new sketch is placed as `sketch.new`, in the body given or selected,
else a new body, named after the file unless `name` says otherwise. `sketch`
cannot be combined with any new-sketch placing argument, including `name`.

Hidden elements and dashed strokes become construction. Shapes come in as
outlines, not paint: regions decide what is solid, with nested loops making
holes, equivalent to even-odd fill. An open stroked path stays an open centre
line and is left out of the profile; convert a stroke to paths in a vector
editor first when its thickness should make material.

Text is left out: convert lettering to paths first, or use `sketch.text`.
Raster images, unsupported elements, unresolved or cyclic `use` references
and degenerate curves are counted in `skipped` and named in the log. CSS
stylesheets, paint, clipping, masks, filters and animation are not read.
Local `use` references are supported; references to other files are not.
Compressed `.svgz` files must be saved as plain SVG first.

Malformed path data keeps its segments before the fault and logs a warning.
Unreadable files, invalid XML, a non-SVG root and drawings with no usable
curves are refused. A failure stores nothing. Import is one undo step, and
the source file is not kept as a document asset.

The answer names the `sketch`, the final `scale` along X, the bounds' `size`
in millimetres, counts of `lines`, `arcs`, `circles`, `ellipses`, `splines`
and `construction`, and `skipped` counts for `text`, `images`, `other`,
`uses` and `degenerate`.

See also: `sketch.import_dxf`, `sketch.text`, `sketch.join`, `sketch.repair`

### Pad a ring and cut a matching recess in a plate

```lua
local path = pc.file.temp_path{name = "ring.svg", text = [[
<svg xmlns="http://www.w3.org/2000/svg" width="30mm" height="30mm" viewBox="0 0 30 30">
  <path d="M25,15 A10,10 0 1 0 5,15 A10,10 0 1 0 25,15 Z M20,15 A5,5 0 1 0 10,15 A5,5 0 1 0 20,15 Z"/>
</svg>]]}
local imported = pc.sketch.import_svg{path = path}
assert(imported.arcs == 4, "two closed loops of two arcs each")
local pad = pc.design.pad{sketch = imported.sketch, length = 2}
assert(#pc.doc.rebuild() == 0, "the imported ring pads")
local volume = pc.doc.measure{body = pc.doc.feature{id = pad}.body}.volume
-- Volume in mm³, allowing 0.001 mm³ for the solid measurement.
assert(math.abs(volume - 2 * math.pi * 75) < 1e-3, volume)

local plate = pc.sketch.new{plane = "XY"}
pc.sketch.rect{sketch = plate, x = 0, y = -30, width = 30, height = 30}
local block = pc.design.pad{sketch = plate, length = 4}
local body = pc.doc.feature{id = block}.body
local top = pc.sketch.import_svg{path = path, body = body, offset = 4}
pc.design.pocket{sketch = top.sketch, depth = 2}
assert(#pc.doc.rebuild() == 0, "the same outline cuts a recess")
assert(math.abs(pc.doc.measure{body = body}.volume - (3600 - volume)) < 1e-3)
```

### An exact Bézier lens

```lua
local path = pc.file.temp_path{name = "lens.svg", text = [[
<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm" viewBox="0 0 10 10">
  <path d="M0,0 C0,10 10,10 10,0 Z"/>
</svg>]]}
local imported = pc.sketch.import_svg{path = path}
local regions = pc.sketch.regions{sketch = imported.sketch}
assert(imported.splines == 1 and imported.lines == 1)
assert(#regions == 1, "the cubic and its chord close a lens")
-- Exact integral of this cubic's enclosed area, within 0.000001 mm².
assert(math.abs(regions[1].area - 60) < 1e-6, regions[1].area)
```

### Import into a sketch, then undo once

```lua
local s = pc.sketch.new{plane = "XY"}
pc.sketch.line{sketch = s, x1 = 0, y1 = 0, x2 = 5, y2 = 0}
local before = #pc.sketch.geometry{sketch = s}
local path = pc.file.temp_path{name = "side.svg", text = [[
<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm" viewBox="0 0 10 10">
  <line x1="5" y1="0" x2="5" y2="-5"/>
</svg>]]}
local imported = pc.sketch.import_svg{path = path, sketch = s}
assert(imported.sketch == s and imported.lines == 1)
assert(#pc.sketch.geometry{sketch = s} == before + 2, "one line and one new end")
assert(pc.doc.undo() == "sketch.import_svg")
assert(#pc.sketch.geometry{sketch = s} == before, "only the imported line undoes")
```

## sketch.export_dxf

At true scale, R2000, the unit declared. Lines, circles, arcs and B-splines are
written as themselves, other curves as polylines within 0.01 mm, on layer ELEMENTS,
construction and projected guides dashed on CONSTRUCTION. The pictures' edges,
thinned to 0.01 mm, go dashed on PICTURE_EDGES; text blocks as TEXT on NOTES,
with a traceability line under the drawing: the scale, each picture's mm per
pixel and where it came from, and the sketch's frame. Points are left out.

See also: `sketch.export_csv`, `sketch.import_dxf`

### A circle in inches, read back

```lua
local s = pc.sketch.new{plane = "XY"}
pc.sketch.circle{sketch = s, x = 0, y = 0, radius = 25.4}
local path = pc.file.temp_path{name = "circle.dxf"}
local out = pc.sketch.export_dxf{sketch = s, path = path, units = "inch"}
assert(out.curves == 1 and out.notes == 1, out.notes)
local function radius(sketch)
  for _, e in ipairs(pc.sketch.geometry{sketch = sketch}) do
    if e.kind == "circle" then return e.radius end
  end
end
local inches = pc.sketch.import_dxf{path = path, scale = 1}
assert(math.abs(radius(inches) - 1) < 1e-9, "written in inches")
local back = pc.sketch.import_dxf{path = path}
assert(math.abs(radius(back) - 25.4) < 1e-9, "declared in inches")
```

## sketch.export_svg

At true scale, one unit a millimetre, every curve a polyline within 0.01 mm of
it; construction and projected guides dashed. Points are left out; the
traceability line is written under the drawing.

See also: `sketch.import_svg`

## sketch.export_csv

A `#` traceability line (scale, its source, frame), a header, then a row per
element (kind, id, drawn or construction, its points, radius and length) and
per dimension (kind, id, name, driving or reference, value and unit). Lengths
in mm, angles in degrees.

See also: `sketch.export_dxf`

### A line's length

```lua
local s = pc.sketch.new{plane = "XY"}
pc.sketch.line{sketch = s, x1 = 0, y1 = 0, x2 = 30, y2 = 40}
local out = pc.sketch.export_csv{sketch = s}
assert(out.csv:find(",50,,mm", 1, true), out.csv)
assert(out.csv:sub(1, 2) == "# ", "the traceability line first")
```
