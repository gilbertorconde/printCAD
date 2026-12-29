# Release notes

Each release is a `## <version>` heading, its topics `### <topic>`, and one
bullet per change. The start page's What's new shows these, the running
version first.

## 0.25.0

### Documents
- Older documents upgrade in memory when opened. The original file stays unchanged until you save. Choose Save As to keep it.
- New documents remember which version of printCAD created them. Each save records the application and kernel versions separately from the writer of each generated shape.

### Design
- A fillet around the floor of a pocket can be wider than the rounds in its corners.
- Setback corners of one radius keep their shape whichever order the faces come in. Each side of the corner has its own face. You may need to pick a face again when reopening an older design.
- Cuts and intersections keep narrow parts of a face boundary in more cases, including on moved and mirrored parts.

### Import and export
- STEP assemblies can mix inches and millimetres without changing the size of their parts. STEP dimensions and tolerances use their stated units, and datum references follow their stated order.
- IGES exports report names they can keep only in part, including names with accented letters.
- 3MF exports are compressed.
- When reading a saved shape, printCAD uses its edges to tell how a trimmed cone was measured. If the two readings disagree and the edges cannot settle it, the shape reports an error instead of changing size.

### Measurement and repair
- Volume and area measurements account for curved faces that cross a surface seam and bands bounded by circular rims.
- Repair shape can restore a missing seam between two circular rims and keeps the solids beside loose faces.

### Kernel
- Built on ogeom 0.28.0.

## 0.24.0

### Sketcher
- Import an SVG drawing as editable curves in a new sketch or the one you're editing. Closed outlines can be padded or pocketed, with nested loops as holes.

### Design
- Loft can meet its first and last sections squarely, follow a direction, or continue a picked face's slope or curvature.
- Fillets can roll over a low step onto the face beyond. A round that would lose contact with its supporting face is refused.
- Where inside and outside rounds meet, Fillet can keep short contacts and sharp seams and finish both rounds on a flat face.
- Defeature removes rounds, chamfers, holes, bosses, slots and keyways up to the sizes you set. A file with a Defeature step needs this version or later to rebuild it.
- Draft can pull both ways from a parting line, splitting faces where they cross the neutral plane.
- Offset and Move faces can carry a face past a chamfer, widen a bore past its counterbore, or turn a boss into a pocket and back.
- Cosmetic threads follow tapered faces. BSW, BSF and BSP threads have rounded roots and crests.
- Faces on sweeps, lofts, sheets, rib webs and raised or recessed lettering take their names from the curves and faces that made them. You may need to pick some of them again in older files.

### Surface
- Loft and Sweep can start or end square to a section, along a direction, or matching a face's slope or curvature.
- A guided loft can follow a face along its first or last guide, even from corner to corner. It can also pass through arcs of different radii.

### Import
- Repair shape collapses short edges and reports any that remain. Meshing warns about triangles facing away from their surface.
- IGES imports keep body and face colours.

### Export
- STEP and IGES exports keep body and face colours. IGES can write solids as trimmed faces for readers that need them.
- 3MF exports name the application, version, drawing and material. A body with several face colours is written as one volume per colour, each with the body's material.

### Kernel
- Built on ogeom 0.27.0.

## 0.23.0

### Design
- Text and Wrap raise and sink letters much faster on curved faces: three words take about 0.6 s on a cylinder and 1 s on a cone, where they took several seconds.
- Text wraps round a ruled loft between circles, and letters drawn with a single-edge outline build.
- Thread cuts on a conical face as well as a cylindrical one, with the NPT and BSP taper standards for a taper and a straight standard for a cylinder; each refuses the other kind of face by name.
- Draft carries the rounds tangent to a drafted wall with it, and the walls past them, stopping at sharp edges; a pick that left a tangent round out failed before.

### Kernel
- Built on ogeom 0.24.2.

## 0.22.0

### Design
- Loft, Pipe, Revolution, Groove and Helix start from picked flat faces of the body, no sketch needed: a loft through the faces in the order picked, a pipe along a sketch or picked curves, a turn about a picked edge or datum line. A file whose Pipe, Revolution, Groove or Helix takes a face as its profile opens only in this version and later.
- Text and Wrap on a cylinder, cone, sphere, torus or turned face run round it along its rings: a line of text stays at one height on a cone, and text turned by an angle keeps that angle to the rings.
- Text and Project split a face along many letters several times faster, and raise or sink all the letters in one step.

### Kernel
- Built on ogeom 0.23.6.

## 0.21.0

### Design
- Lofts and pipes through several sections name each wall after the profile segment that swept it, and their ends start and end. Some loft and rib faces carry new names, so a pick on one in an older file may need picking again.
- A pipe through a section at a sharp corner of its path is mitred at the corner.
- Tapered up-to-shape pads, and pads up to a curved face, stop exactly on the faces they reach.
- A sketch of several regions pads, pockets and sweeps in one step.
- Ribs are built by the kernel's own rib.
- Tangent chains are followed by the kernel and run past an imported arc's loose vertex.
- Surface paths, rails and boundaries join a body's edge and a sketch line that meet within the join tolerance.
- Project and wrap split faces through the kernel, skipping curves that miss the face.
- A nearly flat arc builds whole.

### Mesh
- Scan fits onto round solids keep the points on their caps.

### Measure and inspect
- Curvature maps read correctly everywhere, poles of a ball included.

### Print layout
- Each part rests on the largest face it stands steady on, never one it would tip over from, and a layout made again for another bed reuses the rests it found.

### Kernel
- Built on ogeom 0.23.5.

## 0.20.0

### Design
- Loft from flat faces alone, no sketch needed; a face facing down winds with the sections beside it instead of twisting the loft.
- Pipes, pads, pockets, revolutions, lofts, plane cuts, wraps and threads name their faces from how the kernel built them, so picks on them hold through more edits. Some of these faces carry new names, so a pick on one in an older file may need picking again.
- Thread is cut by the kernel's own thread, and its round faces and bores measure exactly.
- Up-to-shape pads and to-first or to-last stop exactly on the faces they reach.
- Rib thickens along the sketch's normal; Thickness on both sides builds in one step.
- Path patterns turn their copies smoothly along the path.
- Surface paths, rails and boundaries chain curves from separate sketches.
- Tangent chains stop at corners where smooth edges meet; refused rounds and bevels name the edges at fault.
- A fresh solid's narrow faces are named apart from their wide neighbours.

### Sketcher
- Edits on large sketches cost what they change: a 1600-element script runs in a fraction of a second instead of seconds, and drags and conflicting edits are faster.
- Offset any chain of lines and arcs through the kernel, closed or open.
- Notes on sketches: on an element, a constraint or dimension, or a point of the plane.

### Mesh
- Meshes for display, STL and 3MF come from the kernel's own face meshes: watertight, exact in f64, cached between rebuilds.
- 3MF colours follow each face exactly; mesh pieces join whatever their winding; intersection repair is more reliable.
- Scan fits land on a solid's exact faces, and free-form fits grow over smooth regions.

### Measure and inspect
- Distances, sections, edges, face areas and mesh health are read from the exact shape, not a mesh.

### Files and documents
- Two copies of the app opening one document share one document server.
- A failed script or agent run takes back only its own edits, and the feature being edited stays open.

### Scripts, agents and the assistant
- Queued chat messages can be reordered, edited in place, removed or sent now.
- doc.faces and doc.edges list every name a face carries; face names cross as strings, and whole numbers stay exact.
- design.loft takes faces as its sections.

### Kernel
- Built on ogeom 0.22 and its later fixes (main at e9546f5).

## 0.19.0

### Design
- Fillets and chamfers choose what happens where they run into other faces: blend into a round they meet, hold an edge, trim through, or round through a narrow passage. A boss's foot round now blends into the edge round beside it.
- A round or bevel previews at once; its drag limit arrives when it has been read, and every limit is the largest size that builds.
- Chamfers on every edge of a step close its inside corner, and more rounds and bevels build.
- Thread on a shaft's or bore's face, through all if asked; Rib from an open sketch line.
- Fill pattern: a grid or honeycomb over a region.
- Holes for printing: teardrop, flat top and a bridge layer, sized from the sketch or placed on a face. Countersinks and counterdrills given no angle take the usual one.
- Features that change nothing warn; Thickness with no open face seals a hollow.
- Project follows its faces; mirror, split, draft and wrapped text follow the model; pattern spans always hold.
- Drag handles are arrows, and the edited handle stays lit.
- Fillet and Chamfer use the sketch's corner icons.

### Sketcher
- Edits, drags and hovers on large sketches are many times faster, and the solver finds free points and conflicts far sooner.
- Offset several curves or chains at once.
- Collinear, concentric by Coincident, and polygons sized across flats.
- Clicks snap once and land where shown; coincident corners close loops; slots, polygons and arc ends reuse points.
- Leaving a sketch puts the view back where it was.

### Mesh
- Remesh to an edge length, subdivide flat or smooth, and find and repair self-intersections.
- Split loose pieces into bodies, and cut meshes at an angle.

### Files, export and printing
- 3MF carries each body's colour and its faces' colours.
- Print layout chooses the face a part rests on; export a file per body; send only the selection to the slicer.
- Save all, Revert and Close other tabs. Save, close, quit and export never lose work, and exports wait for the rebuild.
- Linked files survive a moved folder.
- The document server keeps one order of edits for every client: a lost connection rejoins without losing edits or undo, and an unsaved or crashed session's edits come back.
- Undo history takes far less memory, and undoing a feature delete restores it exactly.

### View and interface
- Wireframe draws a solid's edges.
- Clip planes take in previews and what the bench draws.
- Side and bottom panels keep the size given them.
- Start page examples open as documents.

### Scripts, agents and packages
- Agent scripts run sandboxed, and every script has a memory cap.
- doc.undo and doc.redo for scripts and agents; agents see every field of a feature.
- Compiled packages are cached: warm loads are many times faster.

### Kernel
- Built on ogeom 0.21.0.

## 0.18.0

### Design
- Fillet and chamfer choose how their corners close: a fillet's Setback or Rolling ball, a chamfer's Point or Facet.
- Variable fillets: the radius runs along a run of edges from a start radius to an end radius, through any radii set between.
- A fillet rounds to two distances, elliptical or conic, on one edge, a tangent chain of edges or the three edges at a box's corner.
- Auto fillets and chamfers grow past a narrow face, and two distances drag with one handle on each face.
- A round or bevel previews what it takes off, as a pocket does, and its size drags only up to what builds.
- A refused chamfer with Point corners names the edges that fail and offers the largest size that fits, as other refusals do.
- Refine joins the edges a merged seam leaves split.
- The Hole panel draws the hole and the screw it is for, the thread's note clear of the other measures.
- Offset opens a card for its distance.
- Text writes on a face of the solid in one step.
- A Design task leaves the selection it found.

### Sketcher
- Text is one object whose letters are never stored: in a frame or along curves, aligned where asked, and showing what a formula in braces comes to.
- Splines are edited by their nodes, and a Path tool draws lines and curves in one run.
- Rectangle tools propose the whole shape the preview draws, with its sizes in a card until OK; sketch cards ask only what a click leaves to set.
- An option reuses an existing line when a shape is drawn against it, and Auto remove redundants drops a drawn shape's repeated constraints.
- Origin lines have a switch in the view, on by default in a sketch.
- Sketch tools wait in the Tool section, and installed fonts are found by search.
- Every drag with a known limit stops on it, and lengths stop above zero.
- Big sketches, sketches with text and long histories stay fast.

### View and interface
- The left panel folds to a bar of the history's icons.
- Documents, workbenches and chats move by dragging their tabs.
- Bench menus open at the pointer, and every tool with variants shows its arrow in the tool panels.
- The clipping plane leaves the grid and the origin planes whole and caps a cut solid on the plane.
- Preferences search leaves out every block it does not find.
- The drawing values card is a floating card.

### Files and assistant
- Every file dropped or given at start imports, in order; each .prtcad opens in a tab of its own.
- Closed assistant chats stay in a history they can be reopened from.
- A drag reaches the document server and other clients as one change on release, and a task's Cancel takes back through undo.

### Packages
- Workbench packages can use contract 0.1.8 (SDK 0.1.8, `min_contract = "0.1.8"`): a row of icon toggles, cards with OK alone or showing a readout, and a menu opened at the pointer with checked entries.

### Kernel
- The geometry kernel is ogeom 0.19.0: every round and chamfer goes through one blend engine, so the result does not depend on the order edges are picked, and what it does not build is refused with its reason.
- Some chamfers that built before are refused for now: Point corners on a cone's or boss's rim and on some blocks, and bevels along a pocket's floor or other concave edges. Facet corners build most of them; the kernel fix is to come.

## 0.17.0

### Floating cards
- A sketch dimension is edited in a card beside its label, its value selected so typing replaces it. The sketch shows solved at the value while you type; a value it cannot take says why and holds OK back.
- A sketch fillet or chamfer opens a card by the corner with its size, previewing the cut until OK.
- Enter applies a card as one undo step; Escape or Cancel leaves nothing behind, a dimension just made included.
- A new dimension is stored only on OK, and a size of zero or below is refused.
- Workbench packages can show the same cards (SDK 0.1.7, `min_contract = "0.1.7"`). Cards are for quick edits; features such as Pad keep their task panel.

### Sketcher
- Snap cues show what the cursor is on while selecting, and name what a constraint tool's click will take.
- The value card while drawing reads the snapped point, grid and angle step included, not the raw cursor.
- Constraint symbols grow with the label size, and horizontal and vertical distances sit clear of what they measure.
- Horizontal and vertical distance between two lines.
- A dimension the sketch already holds, in any equivalent form, is refused and the existing one selected.
- Snapping picks the same point whatever order the sketch lists its elements in, and stays quick on large sketches.
- Backspace takes back the last line or polyline segment, and an undo mid-run carries on from before it.
- A constraint on a spline drawn through points holds, a tangent join at a shared end meets exactly there, and splines draw through every knot span.
- Lowering a spline's degree or removing a knot reports how far the curve moved.
- Gear, sprocket, shaft and keyway generators refuse sizes that are not numbers, negative keyway sizes and more than 500 teeth.

### Design
- Wrap lays a sketch onto a sphere, a torus or a free-form face, not only a cylinder or cone.
- A refused fillet or chamfer names the edges the kernel blames and offers the largest size it says fits.
- A reference found by position because its name was lost shows a Warning chip on its feature, datum or sketch; one too far away is refused.
- A feature's preview no longer flashes in another feature's task.

### Assembly and Inspection
- An open Move task, pick or drag stays with its own tab; Escape cancels a free drag.
- Cancelling or replaying a drag keeps geared and belted joints in step.
- A Move task whose body is deleted puts back only the bodies still where it left them.
- Best fit lands only on the inputs and tab it was asked for, and Escape stops it.
- A marking is dropped when its scan's mesh changes, and Align by points reads the pins where the bodies are.

### View and interface
- The tool card has a close button; Preferences, General, Tool card shows it again.
- The array spacing and clipping plane handles let go when the window loses focus or the tab changes.
- Custom buttons, check boxes, chips and tabs report their name and state.

### Packages
- A package's background job is delivered only in the tab it started in, and a press held when focus goes is released.

### Kernel
- The geometry kernel is ogeom 0.18.1: fillets and chamfers that close convex and concave corners build, and the corner of an L-bracket builds in seconds.

## 0.16.0

### Notes and the assistant
- Notes sit on a face, an edge or a point of a part, each with a number (#3). The Note tool in the view toolbar places one, and its card writes, answers, resolves, reopens or deletes it.
- A note follows its face or edge through rebuilds; when that face or edge is gone it shows as lost. A note the part hides draws faint.
- Notes are listed in the body's Annotations group in the tree, with Lost and ? chips.
- Typing @ in a chat mentions an open file, the selection or a note, and the agent receives exactly what it points at.
- An agent can read other open files; its changes stay in the chat's own file.
- An agent can add, answer and resolve notes, never reword or delete yours, and reads notes that came with a file as content, not instructions.

### Sketcher
- The sketch grid is the view's grid on the sketch plane: finer lines fade in as the view closes in, and snapping lands on the finest lines shown.
- Regions shade the same while the sketch is open as when it is closed.
- The curve under the pointer lights on its own, not its whole sketch.
- A large change to a sketch is solved in small steps, keeping the shape on its side.
- Panel switches such as Show grid and Snap to grid are kept across restarts.

### Design
- A pipe runs along the curves picked on a sketch.
- A wrap names the surface it cannot unroll onto.

### Tree
- Each row with a problem carries a chip naming it, and the header counts them; a click goes to the next.
- A feature in hand tints the rows tied to it: its users, and a selected one's inputs.
- A bar under the tip row drags the body's tip along its history, and below the last row it drops at the end, building everything.
- A feature that works on the whole body (a whole-body mirror, pattern or fillet) sits at the body's level in build order, not under its first feature.

### View
- The clipping plane aims at a face, a datum plane, three points or the view, with an offset a formula can set and a drag handle.
- Chosen bodies can stay uncut, sections are kept with the document by name, and a second plane makes a wedge.
- Isolate is a view: only the selection shows, with no undo step and the eyes left as saved.
- The status bar shows the mass and volume of the selected bodies in a material picked beside it.

### Panels and packages
- Every task panel is drawn by one system, shared with workbench packages, and the fields of each section line up in one label column.
- Workbench packages can build panels from the same blocks as the built-in panels: sections with counts and summaries, item rows with values and chips, filtered lists, a status line under the title and more (SDK 0.1.4). A package can name the oldest printCAD it needs.
- The tolerance task and a datum's share check box use the same controls as every other panel.

### Fixes
- A reopened document builds its features again and finds their failures.
- A long package call no longer counts time the clock caught up on.
- The task panel no longer stretches a status pill to the panel's height.

## 0.15.0

### Design
- Split… on a body's menu cuts it into two bodies along a plane or a sketch. Each piece follows the body it came from, and changing one piece's cut moves the other's.
- Offset solid grows or shrinks the whole solid by a distance, for a cavity with clearance or a socket with play.
- Scale body scales the solid about its origin, its middle or a datum, by one factor or one per axis, with inch → mm and mm → inch presets.
- Separate pieces makes each piece of a solid in several pieces a body of its own, each following the source.
- Section across X, Y or Z to sketch keeps the outline where a plane cuts a body as a new sketch, closed and ready to pad.
- A Tube primitive (outer radius, inner radius, height), additive and subtractive.
- A pad, pocket, revolution or groove closes a profile whose ends nearly meet, and its task offers Undo the join.
- A pad's or pocket's dragged length snaps to a parallel face of any body shown; Alt drags past it.
- Double clicking a face opens the feature that made it, a picked face lights that feature's row in the tree, and the hover card names it.

### Fillets and chamfers
- A refused fillet or chamfer names the edges that fail, draws them red and lists them in its task, with each edge's reason.
- The task gives the largest size that fits every edge, with Use, and what each failing edge takes alone.
- Leave these edges sharp takes the failing edges out of the feature in one step undo puts back.
- A fillet's Between two faces rounds between faces that share no edge, such as a step across a groove.
- Follow tangent carries on through creases that fade into a tangent face.
- The size handle stands on the edges whatever way they were taken, and typing on a held handle sets its number or formula.
- Kernel refusals show their numbers rounded ("2", not "1.9999999999999998").
- A fuse joins every piece its tool reaches.

### Sketcher
- Closed sketches shade every region in the view, and a click picks a region or a curve; Pad, Pocket, Revolution and Groove start with what is picked.
- Elements nothing left free can move draw blue until the whole sketch is fully constrained.
- Constraint rows in the panel name their elements as chips, element rows carry badges for their constraints, and rows tied to the one in hand light.
- While drawing, the rest of an arc's circle shows as a dashed guide a point snaps onto (Arc helpers).
- Shift's angle step is a setting, 15° by default.
- Continue drawing and Continue constraining switches decide whether a tool stays in hand.
- Labels for a B-spline's degree, knot multiplicity and weights, and a switch for its control polygon, in the panel and on the toolbar.
- Select origin, Select horizontal axis and Select vertical axis, in the Reference group.

### Interface
- Number fields step with the mouse wheel, a tenth with Shift.
- In a narrow window the document title shortens or hides instead of covering the menus, the view toolbar folds its less-used tools into More view tools, and the view's legend and readouts wrap.

## 0.14.0

### Sketcher
- Snaps that meet keep both: a direction that reaches a curve or an axis lands on the crossing, and the click keeps both constraints (the hint names both, "Perpendicular to · On axis"). Auto constraints are on by default and can be turned off.
- A line alone takes a horizontal or vertical distance.
- An arc's dimension switches between its length and its sweep in degrees.
- Cancel in a new dimension's editor takes the dimension away.
- Box selection from left to right takes what the box holds; from right to left, what it touches.
- A click on overlapping geometry picks drawn lines before construction, and a second click steps to what lies under it.
- Hovering a row in the panel lights its element or constraint in the view.
- Points draw on top of the lines meeting at them.
- The two ends of one line or arc are never made coincident.
- A sketch moves off its plane, face or attachment by a placement offset, with no datum plane needed. Creating a sketch offers the selected datum first.
- A closed sketch hides its construction geometry.
- Applying a constraint clears what it took from the selection.
- Ten icons that drew letters are redrawn, and every tool has an icon of its own.

### Task panels
- Every task panel has one header: the task's name, what it edits, its state as a pill, and Cancel and Done.
- The sketch panel shows its elements and constraints together under one filter. Constraint rows name their kind and the elements they tie ("Length · Line 2"), with values plain until the row is hovered or selected. Placement, Solver and Display & snapping fold away at the end.
- Design shows the feature's rebuild state in the header (live preview, rebuilding or failed), lists picked faces and edges as rows, and lines its labels up in one column.
- Escape never ends a task: in the sketcher it drops a half-drawn shape, then the tool, then the selection.

### Toolbar and view
- The standard toolbar row is gone. New, Open, Save, Undo and Redo sit beside the app mark in the menu bar, with the tool search at its right end. Measure, Print bed and Annotations are on the view's pill, and Recompute is on the status bar and in the Edit menu.
- Workbench toolbars are split into finer sections, each panel padded evenly, its tools centred over its caption.
- The grid draws dotted and fainter by default. Its colour, opacity and line style are in Preferences.
- The grid no longer cuts off when you zoom out in an orthographic view, and the sketch axes stay drawn at any zoom or angle.
- The tool tip card over the view can be dragged and turned off in Preferences.

### Design
- A new Mirrored copies what the tree has selected: features, or the whole body when a body is selected.
- A mirrored or patterned Up To Face pocket stops on the mirror of its face.
- Mirrors and patterns of a cosmetically threaded hole are threaded too, in the parts list, callouts and STEP export.
- Accepting a task clears the faces and edges it took from the selection.

### Kernel
- The geometry kernel is at 0.17.1: a whole part fuses with its mirror image where faces meet on the mirror plane, a refine no longer turns a valid part invalid, and mesh to solid merges fewer planes by mistake.

## 0.13.0

### Scans
- A mesh body can be marked as a scan. Mark part of its surface by hand with a window, a brush or a lasso, as one undoable step.
- Opening an STL asks what unit it is in (millimetres, centimetres, metres or inches) and scales it to millimetres. "Don't ask again" keeps the answer.
- PLY, OBJ and 3MF scans come in with their colours, materials and textures.
- Mesh bodies can be shaded as meshed, flat, or smooth across creases below an angle.
- View › Split view puts the scans on one side and the model on the other. With View › Link split cameras off, each side has its own camera.
- Under the clipping plane, closed bodies show a hatched cap and an open scan draws as a shell.

### Inspection workbench
- A new workbench fits planes, spheres, cylinders, cones, tori, circles and lines to a scan's marked surface, or grows one from a single click. Least squares, minimum zone, inscribed and circumscribed fits are all available.
- Builds points, lines, planes and circles from fitted elements, and measures distances, angles and diameters between them, each with a nominal value and a pass or fail band.
- Form, orientation, position, profile, runout and symmetry tolerances against datum frames of up to three references, with material condition bonuses.
- Compares a scan with a reference body and paints the deviation on the scan. It also groups out-of-tolerance hot spots, reads volume errors (material missing or in excess), and can map the scan against one fitted element.
- Aligns a scan by a best fit (over everything or only the marked part), by datums, by points picked on both, automatically, or by its symmetry plane.
- Wall thickness, overhang and fit-check maps, readings under the cursor and readings pinned on the part, all in the document's unit.
- Sections of a scan, single or stacked, with draft, tilt and radius tracked from cut to cut. A scan's shadow outlined with lines and arcs and stood up as a block.
- Reports as CSV, text or a table, and a printable PDF report with views of the parts and their maps. Elements, sections and outlines save as STEP or IGES construction geometry. Tolerances, datums and dimensions go into STEP exports as semantic PMI.

### Mesh workbench
- A scan's edits are kept as a history of steps that can be edited, like features: remove islands, delete or flip a region, cut by a plane, fill holes, smooth, offset and reduce. Each step reports what it did, and a step that fails shows why on its row.
- Booleans with solid bodies or fitted elements, a shell or thickened wall, trimming a solid where the scan breaks off, a cut preview, and mesh export.
- Deviation of the edit colours a scan by how far its edits moved it from the mesh as imported.
- A marked region still works after Reduce: a vertex that the reduction merged is marked when everything merged into it was.

### Modelling from a scan
- The sketcher shows a scan's section on the sketch plane and fits it with lines and arcs. It suggests the round values and relations the fitted geometry was likely designed with, and colours the section by how far it lies from the sketch.
- Sketch on a scan's section or on a fitted plane.
- Design reads a hole's size and nearest standard, a fillet's radius, and a thread's pitch, diameters and hand off a scan. It can snap a face onto the scan, mirror about the scan's symmetry plane, make a fitted element into a body to model on, and paint the scans by their distance to the body being modelled.
- The Surface workbench fits planes, cylinders, free-form B-splines and patch networks to a scan, and trims them by the scan into a shell or a solid.
- The assistant's Model from a scan prompt and the scan-modelling guide take an agent through rebuilding a scanned part.

### Pictures in the sketcher
- A reference picture's edges are found to a tenth of a pixel, and lines and circles fit to them. A click on a point tool lands on the nearest edge, with a magnifier; hold Alt to place it freely.
- A picture's scale comes from its file and stays marked UNCALIBRATED until you calibrate it by a distance or a circle. Its two axes can be calibrated separately and kept as scanner profiles.
- Pictures can be squared to the sheet, turned or mirrored. The separate parts on a picture are found and measured, a part's outline can be read as radius against angle with its teeth counted, and bolt circles are made through circles' centres.
- Save a sketch at true scale as layered DXF (millimetres or inches), SVG or CSV.

### Printing
- Inspection reads a print's shrinkage per axis and its hole and boss errors from a scan. STL, 3MF and Send to slicer can make up for them.
- A calibration coupon to print and scan once per printer and material, from the start page or `doc.coupon`.

### Toolbar, notes and app
- Tool panels (Preferences › General › Interface) replace the tabbed ribbon: one row of panels per workbench, showing only the tools you pin.
- Notes can ask a question pinned to the geometry and be resolved with the answer.
- The open documents, window layout and each file's view are saved while the app runs, so a crash or a killed run keeps them.
- Sketch dimension labels follow the UI scale.
- The geometry kernel is at 0.17.0.

## 0.12.0

### Toolbar and view
- Workbenches are tabs above the toolbar instead of a dropdown. Preferences › General › Interface turns the dropdown back on.
- A tabbed tool ribbon is there to try in the same place: the active workbench's tools sorted into tabs by kind, as larger buttons with their names under the icons. It is off unless you turn it on.
- Hold the right button still over the view and a radial menu of the workbench's tools opens around the cursor; let go over one to start it. Preferences › Input › Radial menu picks the eight tools for each workbench.
- The grid lies on whichever origin plane you look at most squarely and changes plane as you turn the view. Preferences › Display (Scene guides) keeps it on the ground plane instead.
- The origin planes and the move handles' plane squares are fainter inside, so they read by their outlines and no longer hide what is behind them.
- Edges keep their width close to the camera instead of thinning out or vanishing.
- Shift and a right click turn the view to the nearest of the orientation cube's views.
- A touchpad style (Preferences › Input, Pointing device): two fingers orbit, with Shift they pan and with Ctrl they zoom. Pinching zooms in either style.

### Selecting and checking
- Right click where several faces lie under the cursor and Select other lists them all, front to back, to pick one hidden behind another.
- A new Inspect menu holds every check in one place: Measure, the clipping plane, interference, mass and centre of mass, continuity, curvature and zebra stripes. A check from another workbench switches to it.
- The command palette (Ctrl+K) finds the document's features and every parameter with its value, and runs any command typed with its arguments.

### Modelling
- The geometry kernel is at 0.12.0: rounds close more corners, booleans meet more touching and tangent faces, and repairs fix more imported shapes.
- A swept surface follows a path that turns a sharp corner or closes on itself, mitred at each corner.
- IGES files that place other files by reference import with those parts, found beside the file.

### Files
- A file saved by a newer printCAD in a newer format is refused with a message saying so, rather than opened wrong; files from older versions upgrade as they open.
- After a crash, the data folder's crash-reports holds what each tab started from and every step since, to send with a bug report and replay.
- Release downloads carry the geometry kernel's licence (LGPL-2.1) beside printCAD's own.

### Assistant
- A desktop notification says when an agent finished, asks for permission or stopped while the window is in the background (Preferences › AI agents › Notifications).
- Chats name themselves after the first answer, and you can rename them by double clicking the tab.
- A picture on the clipboard pastes into a message with Ctrl+V.
- Agents reach files only in an open document's folder, the temporary folder and folders you allow in Preferences › AI agents.
- An agent can run several commands as one step, all taken back if one fails, and a mistyped command or argument is answered with the name it most likely meant.

### Help and scripts
- Help › Guides and Help › Glossary open the guides and a glossary of printCAD's words.
- `printcad --script` imports files as the app does, so recorded scripts and crash reports that import replay from the command line.

### For package authors
- The workbench SDK is at 0.1.3, still the 0.1 contract. `Registration::radial` names a package's tools for the radial menu. Update printcad-bench-sdk, printcad-bench-api and printcad-kernel-api together.

## 0.11.0

### Workbench packages
- A package can animate: while its drawing moves (a toolpath played back), the view keeps drawing it every frame.
- A package can fill a strip under the view with its own controls (a timeline, play and step buttons, a clock).
- A package's features show how their work stands in the tree: not run, running (with how far), done, warnings, failed or out of date.
- Dragging a package's feature in the tree lets the package place it its own way, or refuse, as one undo step.
- A package can ask for a file to read, and save several files into one folder; both go through the system's dialogs, and Preferences lets you turn either off for each package.
- A package hears that its work finished whichever workbench is on screen, and its Preferences page shows what the work brought.
- A package can light what a click would pick before the click, and pick a vertex: a corner, an edge's end.
- Packages draw more: large meshes updated in part (simulated material at full resolution), a colour per vertex, flat regions filled and hatched, and hints with a small figure under their words.
- A package's diagram can take presses and drags, so it can be a timeline you seek along.
- A package can keep its native helper running and talk to it a line at a time, rather than starting it afresh for each question.

### For package authors
- The workbench SDK is at 0.1.2 (printcad-bench-sdk, printcad-bench-api, printcad-kernel-api on crates.io), still the 0.1 contract: everything new is added beside what was there. Update the three together. `docs/PLUGINS.md` describes each addition.

## 0.10.1

### FreeCAD files
- Fillets and chamfers carry on along every edge that continues a picked one smoothly, as in the source, rather than stopping in a notch where the picked edge ends.
- A round that reaches the end of its edge runs on until it meets the next face, as the source's does.
- Parts mirrored onto themselves build: a body whose last step mirrors the whole part comes in as features instead of the saved shape.
- Drill points, countersinks and every other cone in a saved shape read at their true size, so saved parts measure and take further features correctly.
- A threaded hole whose thread the source only shows comes in with that thread as a cosmetic thread (size, hand), in the tree, the parts list and STEP's callouts.
- The log no longer lists the weight constraints of a spline whose control points all weigh the same.

### Workbench packages
- A package's native helper shows its progress while it runs: each `progress <done> <total>` line it writes moves its job's bar.

### Kernel
- Built on ogeom 0.11.5. Refine merges cylinders and other curved faces split by a mirror or a fuse, not only flat ones.

## 0.10.0

### FreeCAD files
- File › Import reads FreeCAD documents (`.FCStd`) as printCAD's own history: each body comes in with its sketches and features in order, rebuilt as features you can edit. Pads and pockets keep every kind of end, and fillets, chamfers, holes, lofts, mirrors and patterns come in as the features they are.
- Sketches keep what holds them: distances to lines and circles, angles at corners, tangency at an end, splines and the edges projected from the solid. A text keeps its font when the font is installed; otherwise a bundled one stands in and the log says so.
- What cannot be rebuilt comes in as the shape the file saved, and a body whose history does not build shows the saved part whole until it does.
- The import is one undo step, and the log lists everything it left out or kept fixed.

### Sketcher
- A curve that ends tangent or square on another holds still when the sketch solves: a spline ending on an arc no longer shifts a little each time.

### Files
- Open dialogs on Linux offer a file whatever the case of its extension, so `part.STEP` and `part.FCStd` show as well as `part.step`.

### Browser version removed
- printCAD no longer runs in a web browser, and the website no longer carries it. The desktop app opens the documents the browser version saved.

### Kernel
- Built on ogeom 0.11.4. Fillets of many edges at once, fuses with pads drawn from splines and the merging of faces after a feature now build where they failed, and a part read from a `.brep` shape takes further features.

## 0.9.1

### Fixes
- Linked copies and array copies show and export their source's surface texture, mirrored for a mirrored copy, so File › Export, Send to slicer and the print layout give the same result. A copy given a texture of its own keeps it.
- An AI agent asks before writing a picture to a file, as it does before exporting or saving; it still looks at the model through its view tool without asking.
- An AI agent asks before importing a DXF into a sketch.

### Kernel
- Built on ogeom 0.11.1. Meshes drawn in strips convert into faces as printCAD's own meshes do: a narrow band is no longer read as a ball, and a fillet beside a flat floor stays a cylinder. Drills through a converted rough corner cut cleanly.

### Guides
- New guides for the sketcher and for measuring, and every guide brought up to date with 0.9.0. The README links the website and printCAD running in the browser.

## 0.9.0

### Sketcher
- Drawing a line snaps parallel or square to any line it passes near, and onto a line's extension past its end, leaving the matching constraint; dashed guides show the snap, and Preferences › Sketch › Hint lines turns them off.
- A point dragged onto another point or a curve and held there a moment is joined to it with a coincident or point-on-object constraint.
- Every drawing step takes typed values on the view: an arc's sweep, a polygon's turn, a slot's width, the three-point shapes, a shape's first point and more. A field takes a number or a formula over the document's variables, and a typed length no longer flips its line over when the cursor crosses the start.
- Crossing and branching curves make regions: each closed area becomes a region, and Pad, Pocket, Revolution and Groove can build from just the regions you click in the view or tick in the task, so two crossing circles can pad just their overlap.
- Group holds a set of elements together as one rigid piece that still moves and turns (Shift+G); dragging any member carries the whole group.
- Constraint and dimension tools wait for more picks rather than refusing, and take edges of the solid directly: the edge is projected into the sketch and constrained in one step.
- Trim and Extend can cut at the sketch's axes (key U).
- Rotate and Translate patterns can count the original, repeat on both sides, or spread evenly around a full turn.
- A double click on a curve selects its whole chain, on a constraint's glyph renames it, and on empty space turns the view square onto the sketch; View sketch (key V) does the same.
- A radius dimension switches to a diameter and back in its editor, Symmetric takes a curve's two ends about a line, a filtered constraint list can delete what it shows, and copies, patterns and arrays keep text as text.
- A reference picture can be calibrated from two clicks and the real distance between them, optionally turned square and centred on the origin, and a tilted picture now draws in true perspective.
- Text can use any font installed on the machine, and a font file or installed font is kept in the document, so the text rebuilds on another computer. A text's size, spacing and angle can be set by a formula.
- Preferences › Sketch › Appearance sets the label size and font, the dimension and axis line widths and dashes, and the grid's and regions' opacity.
- Projected geometry follows its solid without the sketch being opened, including edges of the sketch's own body, and a sketch whose projected geometry lost its source shows a warning badge in the tree and marks those elements "lost".
- Merge and carbon copy keep projected geometry linked to its source and carry the constraints across a turned or mirrored plane.
- Construction mode is remembered per sketch rather than for every sketch at once.
- Default dimension labels sit clear of the line or arc they measure.
- Sketch numbers are stored at full double precision, so a solved sketch stays exactly solved after saving, typed values keep every digit, and sketches far from the origin keep their position.
- A distance from a line and a tangency to a line keep the side they started on rather than jumping across the line on a large change.
- A new arc slot no longer reports a redundant constraint, a straight slot dragged far keeps its shape, drawing a line to a circle's tangent point keeps the tangency, and repairing a sketch keeps drawn ends drawn (thanks to enomado).

### Design
- Project sketch onto faces splits the faces along the sketch, or embosses or debosses it, and can wrap it round a cylinder or cone so its lengths are kept on the curved wall.
- Circular, Point and Path patterns: concentric rings about an axis, a copy at each of a sketch's points, and copies along a sketch's curves or an edge of the solid. Multi Transform gains the same steps.
- Single occurrences of a pattern or mirror can be skipped by clicking their dots in the view.
- Pocket, Groove and cutting Lofts, Pipes and primitives can keep what they share with the body rather than cutting it away.
- A pad, pocket or hole can start on a datum plane, another sketch's plane or a picked face, and a revolution or groove can start turned.
- View handles for more numbers: lengths, a hole's depth, revolution angles, a draft's angle, a primitive's sizes, fillet and chamfer sizes, and where a feature starts. Handles step coarse or fine with Shift (set in Preferences › Design), the status bar names what is held, and a click on a pad's handle turns it round.
- Holes can carry a cosmetic thread: the bore stays at its tap drill, a thread is drawn inside it, and the designation shows in the tree, the parts list and the annotations, and goes to STEP.
- A datum plane can sit midway between two planes, or bisect two that meet.
- A revolution, groove or helix can take a tilted edge or datum as its axis, projected onto the sketch plane.
- A feature that fuses or cuts can state a boolean tolerance under Advanced, to close a small gap or sliver.

### Arrays and assemblies
- Array of copies repeats a body or a whole component in a row, round an axis, along a path or at a sketch's points, as linked copies that follow the count and spacing. The copies sit under one tree row, the row's spacing can be dragged in the view, a copy can be skipped, and identical copies share one mesh on the graphics card.
- Assembly: select every joint holding a body, turn a joint's zero a quarter turn, and read the unmet and redundant joints in the joint panel.
- Shift-drag moves a whole group of jointed bodies that nothing grounds.
- Exploded view steps can turn and spread their bodies as well as shift them.
- A motion can be recorded as a WebM or MP4 video when ffmpeg is installed. The file name's ending alone picks the format.
- The Placement task moves a body along another body's or a datum's axes, and turns it about its box's middle or its centre of volume.

### Measure
- The measure tool gives the least distance between two faces, two edges or an edge and a face, the distance between two axes, cone and torus sizes, and works with datums.
- Picks run on in a chain, adding up length and area; a click on empty space starts over.
- The readout's unit can be changed, and is saved with the document.
- The Physical group shows a body's inertia about its centre of mass, the origin, an axis, an edge or a datum, and the Assembly's Mass task gives the assembly's inertia.
- The status bar can show a quick measure of the selection; turn it on from the bar's right-click menu.
- A click on a face measures the face, not a point.

### View and selection
- The grid and the origin planes start hidden; View › Grid and View › Origin planes turn them on. While New sketch waits for a plane, the origin planes show and can be clicked.
- A left drag on empty space draws a selection box: rightwards takes what lies inside, leftwards what it touches.
- Drag the orientation cube to orbit, click its house to return home, and double click a face of it to turn there and fit.
- F11 toggles full screen.
- Fit all frames a feature being edited, and in a sketch frames the sketch without turning the view.
- The status bar's Size readout lists X, Y and Z in order, and each readout on the bar can be hidden from its right-click menu.
- Clicking a face picks it more directly and accurately on graphics cards that support it.

### Documents and workspace
- Notes pin a line of text to a point on a body. They follow their face through rebuilds, list under the body in the tree and go to STEP exports with their text.
- printCAD remembers each file's view, the tabs you had open, and the window and panel sizes between runs (Preferences › General › Session).
- Each file records the printCAD version that wrote it. A file from a newer version opens with a warning offering Save As, and saving over a file from another version asks first (Preferences › General › Files turns this off).
- A read-only file shows a lock on its tab and a READ-ONLY badge, and Save becomes Save As.
- Ctrl+click selects several features in the tree, and Suppress acts on all of them in one undo step.
- The configurations table shows every configuration's values, a row each or a column each.
- A document saved by 0.9.0 opens in 0.8.1, with no warning, since 0.8.1 does not read the version stamp. There, features 0.9.0 adds (such as Project, the circular, point and path patterns, a midplane datum, or a sketch holding a Group) cannot be read and do not build; options 0.9.0 adds to existing features (chosen regions, keeping what a cut shares, skipped occurrences, start planes and angles, boolean tolerances, cosmetic threads) are passed over, so those features build as if unset; notes, arrays and the measure unit are left out and lost if saved there; and a body whose stored mesh has a cone or torus face draws nothing until rebuilt (Recompute All) or, for an imported part, imported again. Documents from 0.8.1 and earlier open in 0.9.0 as before.

### Workbench packages
- Packages hear every picked face, a round edge's centre and radius and the kernel's face names, and can ask for a body's holes, a face's edges and loops, and a section by a plane.
- Packages can declare cosmetic threads with their designation, which appear in the view, the parts list and STEP.

### Fixes
- A number field takes a click anywhere in its box, panel buttons keep their label on one line, and remove buttons show their ×.

### Kernel
- Built on ogeom 0.11.0. Projected edges keep their exact shape (parabolas, hyperbolas, and lines and arcs from offset edges), a plane cutting a cone gives the exact conic, and projections and wraps work across a cylinder's seam.
- A cone that ends at its apex meshes without folds, so 3MF exports of such parts come out closed.

## 0.8.1

### View
- A grid on the ground and the origin's three planes give the model something to stand on and be read by: the grid fades with distance and zoom, the planes keep their size on screen, and View › Grid and View › Origin planes turn each off. Both hide while you edit a sketch. Thanks to enomado.

### In your browser
- Large assemblies import, save and reopen in the browser: the 165 MB, 1,189-body Doom 350 assembly imports in about 3 minutes and saves to 184 MB. Its import used to stop at "Preparing… bodies" for good, and saving it crashed the page.
- When the kernel stops in the browser (out of memory, say), the task ends with a message saying why rather than waiting forever.
- The browser keeps saved documents compressed, so they take far less of its memory and storage.

### Documents
- A document keeps each body's mesh as a compact entry of its own, so large documents save smaller and faster. A document saved by this version opens in 0.8.0 with those bodies' meshes missing until they are imported again; earlier documents open as before.
- A compressed `.prtcad`, as the browser downloads one, opens on the desktop with its preview.

### Kernel
- Built on ogeom 0.9.16: parts far from the origin keep their faces and features through conversion, sewing, chamfers, pipes, meshing, booleans and healing, mesh conversion depends far less on the order of a mesh's triangles, and mass properties are exact under a scaling placement.
- STEP files whose round faces start their rims at different points read without falling back, a drill nicking an edge a few microns deep cuts rather than being refused, and a sheared or unevenly scaled shape keeps track of all its parts.

## 0.8.0

### In your browser
- printCAD runs in a web browser, with nothing to install: the website's Try in browser opens it. It draws with WebGPU where the browser has it, WebGL2 otherwise.
- The kernel works in the page's background workers, so the page stays responsive while bodies build, several at once; where the browser allows it, each worker uses several threads.
- The browser keeps your documents: Save keeps one under a name, the start page lists them with their previews, and a card's menu deletes one. File › Download a copy saves a document to disk, and Open reads any `.prtcad` file.
- Autosaved copies come back on the start page after the page was closed, and leaving the page with unsaved edits asks first.
- STEP, IGES and mesh files import, and exports, pictures and recorded scripts download.
- The script console runs Lua, workbench packages install from a file or from the workbench store, and a 6-DoF mouse connects from Preferences › Input › 6-DoF mouse (in Chrome and Edge).
- Left to the desktop app: Send to slicer, the AI assistant, update checks, linking parts from another printCAD file, the scripts folder, and package installs from a GitHub address. A package in the browser has no folder of its own, no network and no helpers.

### Display
- A new renderer: Vulkan on Linux, Metal on macOS, DirectX 12 or Vulkan on Windows. The scene, edges, picking and section cuts look and behave as before.
- Edges draw at the width you set on every graphics API.
- Preferences › General › About names the graphics API in use, and `WGPU_BACKEND=gl` runs printCAD on OpenGL where Vulkan is not available.

### Navigation
- Orbiting and panning follow the drag from where it started, so the same movement of the mouse always gives the same view, however fast the pointer reports.
- Orbit turns about the world's up and stops at the poles rather than rolling over; a saved Camera up setting keeps free rotation.
- Fit uses the narrower side of the view, so a tall window frames the model too, and frames models larger than the wheel zooms out to. Switching between perspective and orthographic keeps the scale at the pivot.

### Assembly
- Move body has handles on the body: arrows, plane squares and a view disc slide it, rings turn it. The panel's Handles choice or Shift+G switches between moving and turning, a held handle shows its value, Shift steps it, and Escape puts the body back.

### Closing
- Closing a tab, the window or the app with unsaved edits asks in printCAD's own window (Save, Don't save, Cancel), quitting asking for each tab in turn. On Linux it no longer needs zenity: without it the close button did nothing.

### Kernel
- Built on ogeom 0.9.14, which runs in a browser. Sections through shallow crossings state their error truthfully, and inside-or-outside checks answer where a ray only grazes a face.

## 0.7.1

### Kernel
- Built on ogeom 0.9.13. The interference check works again on a worm passing through a bearing.
- Thickness and shells work on solids with rounded edges and corner balls, and a drill or cut that the kernel refused on a closed shell now builds.
- Faster across the board in the kernel's measurements: holes and cuts into large drilled parts, volume, mass and filament figures (about twice as fast), shape checks and repairs, STEP and IGES import, pipes along circular paths, thickened spline surfaces and primitives.
- A solid saved by 0.7.0 whose seams were stored loosely is reported by the shape check and mended by Repair shape.
- A small edit to a large part rebuilds in about half the time: the check for an edit that made the same solid no longer meshes every face, and the states a body's builds keep hold only what the solid still reaches.

## 0.7.0

### Kernel
- Built on ogeom 0.9.9: a small cut into a large part costs what it touches (a hole added to a plate of 576 holes takes 0.3 s in place of 1.1 s), and features on imported parts whose fillets carry small rings build, half domes sew into an open dome, mirrored sheets shade the right way, lofts and domes thicken, fillets take a fraction of the time, and a body's saved shape is a fraction of the size (1.6 MB in place of 39 MB for a plate of 576 holes).
- Known: the interference check fails on a worm passing through a bearing, its worm built by this kernel; a fix is on its way in the kernel.

### Surfaces
- A curvature map (Gaussian, mean, largest or smallest) and zebra stripes paint a body with how its surfaces bend, and Check continuity tells curvature continuous joins (G2) from tangent ones.
- Fillet between surfaces rounds between two faces that share no edge, lofts follow guide curves, and a sweep can ride two rails.
- Edges picked on other bodies, solids too, are curves a surface builds from, following those bodies as they change and move.
- A face picked gives its edges at once to the surface tools that take curves or edges.
- Check continuity measures a solid's far ends where they stand: a padded block's top edges no longer show as gaps the pad's length wide.
- An extruded surface whose curve runs along its direction (a line extruded along itself) fails with a message saying so, rather than leaving the body empty.
- A swept surface runs from the end of its path the profile sits by, rather than on past the path's far end when the path was drawn toward the profile.

### Sketcher
- An ellipse showing its foci drags through a circle: a minor radius pulled past the major makes it the major, the foci sliding through the centre onto the new axis.

### Design
- The gear, sprocket and shaft tools ask for their plane as a new sketch does, the clicked face offered first; on a face of the body's own solid the sketch follows it, centred where it was clicked, and the view turns square to it. sketch.new takes a generator.
- The refine after a feature merges only what that feature made with its neighbours: rebuilds take a third to a half less time, and a split kept on purpose stays.
- Borrowed faces are stop faces of an up-to-shape pad or pocket and targets a revolution or groove turns until, and an existing sketch maps onto one from its tree menu (design.map_sketch), following it.
- A chamfer by two distances, or by a distance and an angle, keeps each distance on its own side all along a tangent chain, where the faces change from a flat side to a round and on.
- A gear's root is the one a rack cutter leaves, undercutting the flanks of a pinion of few teeth.
- Gears and sprockets take a keyway in the bore, and the Keyway generator draws a shaft's key slot to pocket, both sized by the standard key (DIN 6885) unless given.

### Printing
- The parts list says how many of each part to print (one per body unless you set another count), the volume of a piece and the filament it takes in the material you print in (PLA, PETG, ABS, ASA, TPU, Nylon, PC or a density of your own), and adds up the whole print. asm.print_material sets the material, asm.part a count.
- A hole takes a nut trap: a hexagonal pocket for a captive nut at its mouth or where it ends, sized from the ISO 4032 or DIN 934 nut of its metric thread with a clearance, or of a size of your own, turned as you like. design.hole takes it as nut_trap.
- File › Print layout lays every part flat on the bed, on its largest face it can stand on, as many copies as the parts list prints, packed in rows with a gap, extra plates beside the bed; the view shows the layout while the task is open and the model stays where it is. Export and Send to slicer write the layout when asked (Laid out for printing, Preferences › Printing › Send the print layout). doc.print_layout answers it to a script, file.export and file.send_to_slicer take layout = true.

### AI assistant
- doc.faces and doc.edges give a moved body's faces and edges in its own frame too (frame = "body"), as features take them.

### View
- A new view, and Fit all, look at the model from above at a corner; they looked up at it from below. An opened document is framed once its bodies have their shapes, and its saved preview is drawn from above too.
- A mouse release a panel, a dialog or a bench took no longer leaves a drag held, which turned the next right-button pan into a roll.

## 0.6.0

### AI assistant
- Agents find commands by the words of a task: a search that knows CAD synonyms ("hole", "round the edges", "shell a box"), and a describe that copes with bare names and typos.
- Every command an agent can run carries notes on what it refuses or does silently, related commands and a working example; the test suite runs every example.
- Seven recipes for common parts: a plate with a hole, a bracket, a bushing, a flange, a configured plate, a hinged arm and surface shells.
- The view tool draws fixed views framed to the bodies asked about, with outlines, highlighted faces or edges, markers, a section and x-ray; doc.picture writes the same picture to a file.
- A Lua script answers what it returns, and doc.edges lists a body's edges as fillets and chamfers take them.
- A script that stops with an error takes back what it changed.
- A chat comes back with its document, even one started before the file was saved or after it moved.

### Surfaces
- Sweeps along a line into a tangent arc, fills of loops that leave their plane, a tangent cap on a tube, thickening across creases and between arcs, and exact measures of sewn boxes now build.
- Extend works on extruded and revolved surfaces, and Split lands a sketch on a curved face as seen square to it.
- A step that fails leaves the body its history before it, and the steps after it say they were not built.
- Deleting a step rebuilds its body.
- surface.set changes a step, surface.check reports how faces meet, and every step's command takes its fields by name.
- Open surfaces report no volume.

### Design
- Delete faces on a pocketed bore, moving a bore sideways and the centre line of a pipe with sharp corners work.
- A refined bracket and part-turn helices measure exactly.
- A formula that fails stops its feature's build with the formula's error.
- Clearing a formula keeps the number it gave.

### Sketcher
- Geometry taken from another sketch follows it.
- A sketch whose constraints conflict fails the features built on it instead of padding a distorted shape.

### Assembly
- Its panels use the same declared widgets packages use.
- Motion over time and Save assembly state have their tools and keys.
- A grounded body's joint moves the body at its other end, and joints that cannot hold are named.
- An interference check goes on past a pair it cannot check, and lists it.
- The mass panel uses each body's material.

### Workbench packages
- A CAM example package: a pocket toolpath worked out as a job, drawn over the model and saved as G-code.
- New panel widgets: header, value, row, hint, slider, an editable table and a sheet.
- A package can read a sketch's closed loops, and can declare the parts it makes as bought, which the parts list and exports respect.

### Documents
- Pictures and previews show face colours.
- A frozen body keeps its solid through a recompute, and a refused reorder changes nothing.

## 0.5.0

### Surfaces
- A Surface workbench: extruded, revolved, planar, filled, ruled, lofted, swept, offset and blend surfaces, from sketch curves (open or closed) and from picked edges.
- Sew joins a body's surfaces, across a gap you set if they do not quite meet, and a shell that closes becomes a solid.
- Surface fillet, Extend, Split, Trim by plane, Thicken and Mirror work on the surfaces you have.
- A filling takes any number of sides and meets the surfaces around it touching, tangent or curvature continuous.
- Check continuity labels how a body's faces meet across each shared edge.
- Create sketch works in a surface body, and a tool stays dimmed until it has what it builds from.
- Surface bodies export to STEP.

### Selection
- Ctrl+click picks several faces of a body, and edges with them; the status bar counts what is picked.
- Offset, Move and Delete faces, Thickness, fillets and chamfers by faces, Draft, Appearance and Surface texture take every picked face.

### Sketcher
- A closed sketch shades its regions outside edit mode too.

### Assistant
- The agent's replies show as formatted text, with a copy button on each message and code block.
- The chat header jumps between your own messages, and Up recalls the last one you sent.

### Workbench packages
- A double click on a package's feature opens it in its package.
- A package can remove a body it made, so cancelling a new part leaves no empty body behind.

## 0.4.0

### Workbench packages
- The workbench store: Preferences › Workbench packages › Browse lists the packages of every store you keep, with a word of care about third-party software, and installs one with a click.
- Stores have a tab of their own: printCAD's store comes first and is removable, and any other can be added by its address.

### Rebuilds
- Editing a feature rebuilds from that feature on, not the whole history, and an edit that makes the same solid as before stops there.
- Faces an edit left alone keep their meshes and outlines, and bodies build side by side.
- While a value is dragged the body meshes coarse and only the latest shape builds; it turns fine once you stop.

### Import and repair
- Solids with internal voids read, repair and export as they should: a void written the wrong way out reads as a void, repair keeps it in place, and STEP export keeps it.
- Replace shape from a STEP or IGES file takes the file's exact solid.
- PLY, glTF and VRML meshes offer Convert to solid.
- A converted solid still in facets says so, and a feature failing on it says to refine the body first.
- Repair says when it turns faces or widens tolerances.

### Sketcher
- An ellipse's minor radius dragged or set past the major becomes the major.
- A selected corner relates the constraints of every curve meeting there.

### Design
- A pad's or pocket's custom direction takes formulas.

### Interface
- The view's toolbar, cards and cube draw under dialogs and menus.
- The navigation style setting is gone; it had one style to offer.

## 0.3.0

### Import and repair
- Imported and converted solids take features: their shape becomes the body's Base, and Replace shape reads it again from another file with the features building on it.
- Convert to solid is quick and keeps curved areas as facets; Refine shape then finds their cylinders, cones, spheres and tori.
- Delete faces, Offset faces and Move faces edit an imported solid directly, the neighbouring faces following.
- Recognize holes turns a solid's round holes back into Hole features you can resize.

### Design
- Part Design is now called Design.
- Pad and Pocket push or press a picked flat face, no sketch needed.
- Surface textures: knurls, ribs, dots, hexagons and more, or a picture, pressed into chosen faces, shown in the view and written into STL and 3MF exports.
- Features drag to another place in their history in the tree.
- Curved solids draw at a smoothness you choose, finer by default.

### Sketcher
- A line dragged from its end becomes a tangent arc.
- Closed regions shade and loose ends are ringed while you edit; a profile is the sketch's closed loops, stray lines left out.
- A face picked for external geometry brings every edge around it, splines come in exact, and projected geometry draws dashed while it only guides.
- A reference picture on the sketch plane to draw over.
- Editing a sketch can cut the view at its plane (Section view, per sketch or in Preferences).
- Closing a sketch leaves it selected, ready for a feature.

### View
- A pick filter for faces, edges or whole bodies, and a double click on an edge selects the edges running smoothly on from it.
- Look at turns the view square to a face; the tree row under the pointer lights up what it stands for.
- File › Save view as picture writes the view as drawn to a PNG.

### Documents
- Autosave keeps a copy of edited documents, and the start page offers it back after a crash.
- Drop a file on the window to open or import it; Ctrl+Shift+T reopens the last tab closed.
- Cancelling a feature puts its body back exactly as its history has it.

### Interface
- Toolbar groups drag to where you want them and stay there; menus fit the window.
- Shift+Space repeats the last tool, and the command palette lists what you ran lately first.
- The status bar opens the log, the console and the assistant, and the pointer shows a busy arrow while work runs.
- Help › Check for updates, and a notice when a newer release is out.
- Number fields keep the value they show; offsets take zero and negative values.

### Assistant
- Messages sent while the agent is working wait in a queue you can edit.

### Scripting
- `doc.set_textures`, `doc.refine`, `doc.replace_shape`, `design.recognize_holes`, and `design.*` names for the Design workbench (`part.*` still works).

## 0.2.0

### Sketcher
- Text: a string in a font, size and spacing, as outlines that pad and pocket like any profile, standing on a point constraints can hold.
- Splines can be weighted; Convert to B-spline turns lines, arcs, circles, ellipses and conics into exact splines; degree, knots and weights are edited in the panel, with curvature combs to check the shape.
- Trim, extend and split work on ellipses, parabolas, hyperbolas and splines, and every curve stops at the ones it crosses.
- Fillet and chamfer between any two lines, arcs or circles, even ones that do not meet.
- Offset rounds corners, copies to both sides, replaces the original or stays linked to it by one dimension.
- Linked copies and arrays keep the originals' size and are spaced by one editable pitch.
- A sketch attaches by a mode (on a face, through three points, square to an edge…) as a datum does, and one on a datum can shift across it and turn on it.
- External geometry from another sketch or a datum, followed when they change, and external geometry that counts in the profile.
- Constraints on every kind of curve, smooth joins, an ellipse's radii and a spline's or conic's length as dimensions, and more constraints.
- Repair a sketch that has lost points, and set how far the solver goes.
- Rounded rectangles, slots and arc slots keep their tangents and equal radii when dragged.
- A negative horizontal or vertical distance puts the point the other way.
- Generators: internal ring gears with addendum and dedendum settings, and a shaft's loads with its stresses and deflection.

### Part Design
- Drag handles in the view set a pad's or pocket's length and a fillet's or chamfer's size.
- Duplicate, copy and paste features, and move a feature to another body.
- Pads and pockets stop on planes, run along a datum, a sketch line or the body's axes, start away from their profile, and take a borrowed face as their profile.
- Lofts go to a point, through several sections to one, or from faces of the solid; pipes run along edges of the solid or from a face, close to a point, and can keep their section fixed in space; a ruled loft joins unlike shapes.
- Revolutions turn about the body's own axes, and a helix about its sketch's normal.
- Datums attach in more ways: on another datum, square to a face, along an edge, through a line and a point, where a line meets a plane; and tilt.
- Borrowed geometry can be moved, fill closed edges into a face, or lend a whole solid.
- Mirror, draft and boolean take datum and edge references; thickness can grow both sides; one boolean takes several tools.
- Holes: a clearance of your own, more screw seats, and thread lengths.
- Primitives attach like datums; ellipsoids can be cut; prisms can lean.
- A through-all pocket centred on its sketch cuts both ways.
- Fillets on closed rims, and full-turn revolutions and grooves that fuse or cut cleanly.

### Assembly
- More joints: ball, universal, pin in a slot, along a path, cam and follower, and a tab centred in a slot, with point anchors and an offset on each end.
- Joints go to the origin's planes and axes and to datums, follow the faces they were picked on, can change kind and faces, and are listed under the body they hold to.
- Components: bodies grouped in the tree, nested, rigid (moving as one) or flexible (their joints live).
- Parts from other printCAD files, linked: marked when the file changes, reloaded or opened from the tree.
- Linked copies of a body, in a row, turned about an axis or mirrored, placed by dragging; replace a body and keep its joints.
- Rigid groups, redundant-joint report, and one conflicting joint no longer holds up the rest; a joint that cannot hold is not made.
- Motion over time: joints driven by formulas of t, with traces, speeds and plots, and a check for collisions along a motion.
- Saved states to return to, stepped exploded views kept in the document, and move arrows and rings on a body.
- Clearance check, mass and centre of mass, and interference checks that work at any turn.
- A numbered parts list kept in the document, with bought parts and columns of your own, listed by component if you like.
- Turning either of two coupled hinges turns both; a slider turns its body onto its axis.

### Documents
- STEP export writes several bodies as an assembly of shared parts.
- Configurations can leave bodies out.
- Record animations as GIF or numbered PNG frames as well as animated PNG.

### Interface
- Right-click menus on tree rows and bodies: Appearance, Placement, material, face colours, freeze, make unselectable, linked copy, move in history, copy formulas and more.
- Appearance, Placement and Move after open in the task panel and show every change as you make it; OK keeps it, Cancel puts it back.
- A palette of colours plus your own kept colours; single faces can have their own colour.
- A material gives a body its mass.
- Measure edges, faces, radii, areas and angles.
- Isolate a body and show every body again.
- F2 renames and Alt+Enter shows the properties of the selected tree row.
- An application icon, and a Linux install script in the download.

### Scripting
- `doc.set_body`, `doc.set_face_color`, `doc.linked_copy`, `doc.move_after` and `doc.recompute`.
- Datum references work either way, a thread can be given as `"M6"`, and `{}` stands for an empty table of settings.
- `sketch.rect` and `sketch.polyline` hold level and upright sides.

## 0.1.0

### Documents
- Several documents open at once, one per tab, each with its own undo history and camera.
- A document is served by its own local document server; saving never holds the window.
- Export the solids to STEP, STL or 3MF from the File menu; the mesh formats use the tessellation tolerance you choose.
- STEP can also go out with every surface a NURBS, for tools that read no other kind.
- Send to slicer (Ctrl+P) opens every visible body in your slicer, set in Preferences › 3D printing.
- Recent documents show a rendered preview, saved with the document.

### Sketcher
- Lines, polylines with tangent arcs, rectangles, polygons, circles, arcs, ellipses (by centre or three points), arcs of ellipses, B-splines and slots.
- Geometric and dimensional constraints, solved live, with a message for every conflicting or redundant one.
- A new dimension asks for its value by its label: type a number and press Enter, click a variable to have it read that, or save the value as a new variable on the spot.
- Trim, extend, split, fillet, offset, mirror, move, rotate, scale and arrays.
- Carbon copy brings another sketch's geometry in; merge makes one sketch of several.
- File › Import reads a DXF drawing into a new sketch in the drawing's own units: its lines, arcs, circles, ellipses and polylines (bulges as arcs) as sketch curves, splines as lines along them, hidden ones as construction, with ends that meet joined so outlines close.
- External geometry projects a solid's edges into the sketch as fixed references to constrain against, kept up to date when the solid changes.
- Rendering order puts construction or normal geometry on top.
- Drawing snaps to the origin and the two axes as it does to drawn geometry, and pins the new point there.
- Undo inside a sketch takes back the last thing done, not the whole editing session.
- Sketch edits keep the shape: moved, turned, scaled or mirrored geometry stays where it was put, copies keep their constraints, fillets stay tangent, trimmed and split lines keep their line, dragged points stay under the cursor.
- Polygons, slots and centred rectangles are held in shape as they are drawn: a polygon regular on its circle, a slot's sides tangent to its caps, a centred rectangle symmetric about its centre.
- Clicks that do nothing say why, overlapping constraint icons spread out to be clickable, and every preview matches what the click makes.
- Snapping works the same in every drawing tool and every click: to endpoints, centres, the origin, crossings, the middles of lines, square to a line or touching a circle from the last point, curves and axes, and level or plumb with the last point. Each has its own marker and name at the cursor, the click lands exactly where the marker is, and the point stays there by a matching constraint.
- Check wall thickness draws the profile's medial axis, marks where walls are thinner than the minimum set in Preferences › Sketcher, and labels the thinnest one.
- Rectangles from three corners, or from the centre and two corners, and a frame with its wall in one step.
- B-splines of degree 2 to 5, drawn through the clicked points or on them; a chain of curves joined into one spline; arcs of parabolas and hyperbolas.
- Dragging with Trim trims every curve the pointer crosses.
- Arc length, the gap between two curves, radius or diameter by kind, the angle two curves make where they meet, and refraction; an option to take away the older constraints a new one makes redundant.

- Show internal geometry adds an ellipse's axes and foci, a conic's axis and focus, or a spline's control polygon, tied to the curve.
- Intersection references: the curves where picked faces cross the sketch plane, kept up to date.
- Section view, kept per sketch, cuts away everything in front of the sketch plane while editing.
- Constraint symbols park on a second layer, and the constraint list filters by kind, name, reference, selection and relation.
- Remove axis alignment turns horizontal and vertical constraints into parallel and perpendicular ones so a group turns as a whole.

### Part Design
- The model tree is the body's history in order. Selecting a feature shows the body as it stood there, and a feature made then goes in at that point; selecting the last feature shows everything again. Moving through history is not an undo step. Going back to a point already seen shows it at once.
- A click in the tree selects; a double click opens the feature's settings. A feature stays selected after its settings close.
- A feature's profile is changed in the property panel's Inputs group, which keeps the settings panel to the operation itself.
- Fillets, chamfers, up-to-face stops, datums and sketches placed on a face (their body's own, or one another body lends) keep hold of the faces and edges they were made on when dimensions change or features go in earlier: every face is named by how it was made, and a rebuild finds it by its name.
- Pad, pocket, revolution, groove, loft, pipe, helix and primitives, additive and subtractive, and booleans between bodies.
- Holes to standard sizes, fillets and chamfers on picked edges, draft, thickness, and linear, polar and mirrored patterns.
- Datum points, lines and planes, and local coordinate systems whose planes carry sketches.
- A body's volume, surface area and centre of mass, exact wherever its faces have a closed form.
- While a feature is edited, what it adds or cuts shows see-through in its own colour over the body without it, set in Preferences › Display.
- Centre line measures a tube-like solid between two of its faces: the path through the middle of its sections, drawn over the body with its length.
- Pad and Pocket stop at the first of several faces, run along a custom direction or a picked edge, take their own end condition on each side, and make a picked flat face their profile with no sketch.
- Revolution and Groove stop to the first, to the last or up to a face, and turn about a sketch line, a datum line or a picked edge.
- Holes to ISO metric coarse and fine, unified inch, Whitworth and pipe thread standards, with class and hand; spotfaces, counterdrills and screw seats; angled drill points and tapered walls. See the Hole guide.
- Generators make an involute gear, a chain sprocket or a stepped shaft from their numbers, as a sketch that rebuilds when a number changes.
- Datums attach tangent to a face, through three points, square to or along an edge, through two points, where two planes meet, at a circle's centre, and at a body's centre of mass and inertia axes; one picked on its body's solid follows it.
- Borrow takes another body's sketch, faces or edges into a body, live or frozen: a hole through two bodies, one master sketch for several, a pad up to another body's face.
- Patterns run along a picked edge, a datum line or a sketch's axis, with uneven spacing or a step angle; fillets and chamfers follow tangent edges.
- Pipes take an orientation (standard, Frenet, a guide path, a binormal), a corner mode (transformed, right or round) and extra sections the shape changes through; helices grow per turn, a helix of no height is a flat spiral, and a subtractive helix can keep what is inside it.
- Revolution and Groove stop on any face, curved or flat, and Thickness joins its walls sharp or rounded.

### Assembly
- Bodies can be moved and turned, and keep their own geometry as it was made.
- Joints place one body against another: mate two flat faces, with a gap or facing the same way, line up a pin with a hole on one axis, or hold two faces at an angle.
- More joints: a hinge that leaves only the turn about an axis, a slider that leaves only the slide along one, a fixed joint that carries a body with another, parallel, perpendicular and distance between flat faces, and a round face resting on a flat one.
- Joints that ask for an axis take a round face or an edge: a hole's rim gives the hole's axis.
- Drag a jointed body with the mouse: it follows as far as its joints let it, a door swinging on its hinge, stops where it would run into another body, and undoes as one step.
- Record saves a driven joint's sweep as an animated PNG, and the parts list saves as a CSV file.
- Check interference (I) finds every pair of visible solids that share material, with how much, and draws what they share over the scene; it runs beside the window, with progress and Stop.
- Exploded view (E) spreads the bodies out from the middle of the assembly, and the parts list (B) counts every part with its size, ready to copy for a spreadsheet.
- A hinge's angle and a slider's position can be driven, by a number or a formula, or kept within limits; Play sweeps a driven joint through its range to show the motion.
- Grounding keeps a body where it is; the whole assembly solves together, rings of joints included, and the status bar says what each body may still do.
- Joints solve when made or edited and when a body moves, and undo as one step with the moves they cause.
- Export writes each body where it sits.

### Import
- STEP and IGES import as bodies, assemblies placed as their files say.
- STL, OBJ, 3MF, PLY, glTF and VRML import as meshes, and a mesh converts to a solid on request.
- Every imported body is checked; a broken one shows red and the kernel repairs it on request.
- The dimensions, tolerances, datums and notes a STEP or IGES file carries show over the model and in the tree, and each body lists the layers it is on; View › Annotations turns them off.

### View
- Parts draw in a neutral slate grey and the selection paint is the interface's blue, so white and green sketch lines, dark edges and the selection all stand apart; sketch lines being edited carry a thin dark rim that keeps them readable over any face.
- Faces and edges select one by one; a double click takes the whole body.
- Shaded, shaded with edges, and wireframe; orthographic or perspective with a field of view to taste.
- A clipping plane cuts the view across X, Y or Z.
- A 6-DoF mouse steers the view.

### Scripting
- Lua scripts reach every command of the application and the workbenches under `pc`: sketches and constraints, every Part Design feature and datum, assembly joints, rebuilding, measuring, faces, files and export.
- The console completes command names with Tab, takes several lines, and keeps its history; Save as script turns a session into a script.
- Every `.lua` file in the scripts folder shows in the Scripts menu, the toolbar and the palette, and takes a key.
- `printcad --script build.lua` runs a script without a window, for batch work.
- Scripts run on a thread of their own: the window stays live and the status bar shows the running script with a Stop button.
- Scripts › Record… writes what you do as a script that does it again: every tool ends in the command it stands for, so the recording is the list of those commands, with what it makes named for later lines.
- A script run is one undo step. See docs/SCRIPTING.md.

### Variables and formulas
- Variable sets hold named values defined by formulas (`wall = 3 * Printer.nozzle`), made from the tree's document row and edited in the property panel when selected.
- Any number can be a formula: a pad's length, a hole's diameter, a sketch dimension, a joint's gap, a datum's offset, in the property panel, the task panels or the sketch's dimension editor.
- Units are checked (a length field refuses an angle) and typed values take units (`1 in`); names complete as you type.
- Formulas read other objects' numbers (`Pad.length`, a named sketch dimension); renaming anything rewrites the formulas that use it.
- Configurations give chosen variables other values (Small, Large); switching rebuilds, and export can write every configuration.
- Scripts and agents use them through `var.*`, `config.*` and `doc.set_formula`. See docs/VARIABLES.md.

### AI agents
- The Assistant panel (Windows › Assistant) chats with AI agents that speak the Agent Client Protocol, set up in Preferences › AI agents; several chats run at once, each in its own tab.
- Agents work the document through the same commands scripts use, and see the view and the log.
- Every change an agent asks for waits for your OK unless you allow the chat; each is one undo step.
- Attach files or a picture of the view to a message from the "+" in the chat's bar, by pasting copied files, or by dropping them on the panel.
- The bar under a chat's box sets what the agent offers, such as its permission mode, model and effort, and new chats with that agent keep the choice.
- A document's chats are kept with its file: open it again and they continue where they left off, the conversation replayed.
- `printcad --mcp` serves the running application to any MCP client. See docs/AI.md.

### Workbench packages
- Workbenches others made install from a `.pcbench` file in Preferences › Workbench packages: tools, features with parametric solids, task panels whose numbers take formulas, viewport drawing, commands for scripts and agents, and a settings page.
- Each package runs sandboxed: it reaches its own folder and nothing else unless you allow it to save files, run the programs it ships or use the network, and one that hangs or crashes is restarted, then turned off, without harming the app.
- Packages install from a GitHub repository's releases as well as from a file, and the app checks for and installs their updates.
- Installing, updating, removing or turning a package on or off takes effect at once, without restarting: its workbench joins or leaves the list, and its features in open documents rebuild with the version now running.
- A document opened without the package it used keeps that package's features and shapes, and says which package they need.
- The SDK and a gear workbench to start from are in `sdk/`; see docs/PLUGINS.md.

### Keyboard
- Every shortcut can be changed in Preferences › Keyboard, which also warns when two commands share a key.
- Every workbench has default keys: a letter picks a tool, Shift and a letter its partner (a sketch constraint, or the subtractive form of a Part Design feature).
- 0 to 6 give the standard views, O and P the projection, Shift+F fits the selection, Ctrl+R recomputes, and Space shows or hides the selected tree row.
- Menus, context menus, toolbar tooltips and the command palette show the keys in effect.
