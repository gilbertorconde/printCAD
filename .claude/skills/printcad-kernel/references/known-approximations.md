# Known approximations / roadmap

- `TriMesh.faces` names the kernel face each triangle was cut from, so a click
  selects a whole face, a bore or a fillet as much as a flat side
  (`doc_render::face_pick::face_submesh`). A mesh without faces (a sketch, a datum, a
  document saved before they were recorded) falls back to the plane through
  the hit. References find their faces by name (`kernel_api::naming`):
  the chain names every face as it builds (`kernel_ogeom::naming`: a
  feature's walls after the sketch elements they were swept from, which
  the sketcher's profiles carry as `ProfileWire::names`, traced through
  the kernel's record of the tool's build (`naming::ToolBuild`) where it
  has one (prisms, tapered prisms, revolutions, lofts, pipes) and
  by the segment's middle lying on the wall where it does not (helices,
  whose walls one segment makes turn after turn, spline segments); a
  tool sweeping a face of the solid (padded, turned, a loft's or a
  pipe's face section) names each wall after the face across the edge
  it was swept from (`naming::record_face`), a loft to or from a point
  after its first other section; a sheet extruded or revolved from
  curves names each face after its sketch segment or after the faces
  either side of its picked edge (`naming::record_curve`,
  `Walls::Sheet`), a lofted or swept sheet afresh (ogeom-rs#1778); a
  rib's web, a borrowed face's tool and an absorbed shape are named
  afresh; a loft's walls take the first section's names, as do a pipe's through
  further sections (a wall per side where every section has as many
  sides and the strips hold the tolerance, else one wall round the loop
  bearing every side's name; down a line into a tangent arc, an arc into
  a line or a line, arc and line, a wall per side too; through sections
  with holes each outer side its wall and each hole its bore, a hole
  whose side counts differ between sections one bore bearing every side's
  name, and the ends the first section's start and end); round a sharp corner each leg is mitred and its walls
  are numbered pieces as a plain pipe's, the face the kernel leaves on the
  mitre plane where the legs' sections differ comes of the whole section
  and is named afresh, and that solid's snapshot does not read back,
  ogeom-rs#1467); a pipe's segment sweeps
  a piece of wall per leg, a ruled loft's one per run between sections,
  numbered in the order the kernel built them (`naming::Walls::Along`;
  an extended corner whose angle changes is built of other pieces,
  renumbering those after it), and their ends are the faces the kernel
  marks `SWEEP_BOTTOM` and `SWEEP_TOP`; other tools' ends after
  where they stand; the regions a Project or Text raises or sinks from
  the kernel's records of the split, the copy and the thickening
  (`naming::slab_names`): each wall after the sketch
  segment the split laid its edge along (numbered as a pipe's pieces
  where a segment has several), each top or floor the child `cap` of its
  walls' least name; other new faces by surface kind and facing; a face a
  later op splits, trims or merges after the faces the kernel's history
  says it came from (every `Built.history` an op's kernel calls return
  is recorded, `naming::record`, and followed back), a face generated
  from an edge (a fillet's round) after that edge's two faces, and where
  the history says nothing (a fillet's corner patch, a thickness's
  rims) after the faces it lies on, a face so named also after those it
  covers when the op has no history at all; the faces an op left alone
  recognised by a `Print`; `NameMap::carry` logs how many took each way
  under `printcad.chain`), each op under its
  feature's name (`ChainRequest::tags`, the worker's tags). The
  mesh carries `face_names` (each face's least name), `face_other_names`
  (the rest, which `doc.faces` / `doc.edges` list as `also`) and
  `edge_faces`; a pick keeps them
  (`FaceRef::name`, `EdgeRef::faces`, `FacePick`, `EdgePick`, datum
  anchors, `FaceSupport` of a sketch placed on a face), and a rebuild finds
  a named face or edge by name first (`naming::find_face`/`find_edge`,
  reading the running solid's names the chain sets for the op), falling
  back to the stored point + normal: the nearest face, unless it is
  turned away from the normal (cosine under a half) and a face within
  reach faces its way (`probe::face_within`), so an unnamed pick, as
  scripts make, keeps its cylinder's side when the cylinder grows and
  an end cap comes nearer. A reference whose names are lost is
  found by position only within a tenth of the solid's diagonal
  (`probe::position_reach`, else a `ChainError` saying it is gone), and
  the op that took it is warned (`SolidBuildResult::warnings`, kept as
  the derived `FeatureNode::warning`, the row's Warning chip and the
  scripts' `warning`); a probe's or projection's warning
  (`probe_warnings`, `projection_warnings`, by their place in the list)
  goes to the feature that asked it, a datum or a sketch. Edges picked on
  another body (a surface step's `CurveSource::BodyEdge`, a pipe's
  `EdgesOf`) are found by position, `dressup::picked_edges_elsewhere`,
  since the chain's names are its own body's. A sketch placed on its body's face
  follows it: Design's plan asks where the face stands at the
  sketch's place in history, and `BenchBuild::derive_on_solid` moves the
  plane from the placement it recorded. Design features placed by a face
  follow it the same way (`DesignFeature::placing_faces`: a Pad, Pocket or
  Hole start face, a Mirror, Split or Multi-transform mirror's picked
  plane, a Draft's neutral face, the faces a Project or Text goes on, curved ones
  too, its whole turn taking the cylinder's radius from the answer),
  each asked of the solid before it. One on a face a borrow lends
  (`FaceSupport::lent_by`) is answered from the borrow instead
  (`answer_lent_faces`, which finds the face in the lender's mesh by
  name); `SketchAttachRequest::face_origin` says which a face is, and a
  face of another body is not followed at all. `TriMesh.edge_ids` names the kernel edge of every
  outline segment (the tessellator draws the outline from the kernel's own
  edges, each to the chord the faces agreed on; triangle boundaries are only
  the fallback), so a click within a few pixels of an outline picks the
  whole edge (`app/edges.rs`: hover, Ctrl-additive selection, highlight line
  bodies, the hover card's edge length, the measure tool's snap). Benches
  see picked edges as `ctx.selected_edges` (point, direction, length,
  faces); Design's fillet and chamfer store them as `EdgeSel::Edges`
  picks the kernel resolves through `EdgeSelection::Picked`.
  Follow tangent and the edge click's chain (`QUERIES.tangent_chain`) are
  the kernel's `tangent_chain_with` (`ops/dressup.rs::tangent_chain`) at
  `TANGENT_CHAIN_ANGLE`, through fading creases and back-to-back edges:
  two edges meet only at one vertex (a node at one location, so a pad's
  top loop never joins its bottom loop), however far their curves' ends
  stand from it. `reference_faces` carries a two-distance chamfer's faces
  along the chain by the same test.
- "Through all" derives its length from the base solid's bounding box.
  Up to face (`ExtrudeTermination::UpToFace`, the base's face nearest the
  pick), to first and to last trim a long prism by the half-space of a
  flat target's plane; a curved target is the kernel's prism up to faces
  (`make_prism_until_tapered`) on a natural face of its whole surface,
  pushed out by the offset along an offset surface, so it stops exactly on
  the surface. Up to shape is the same kernel call on the picked faces,
  tapered or not; every face of these tools is named from its history.
- Helix: the height + turns + growth mode sends `SweepKind::Helix` its
  turns and growth per turn (in place of the cone angle); at height 0 it
  is a flat spiral. A subtractive helix with "keep inside" is
  `BooleanOp::Common` (a pattern cannot repeat it).
- Pipe: `SolidOp::Pipe` carries a `PipeFrame` (rotation-minimizing,
  Frenet, auxiliary path, binormal; files with the old `frenet` flag read
  as the first two), a `PipeCorner` and further `sections`; an open path
  runs from the end its profile sits by (`sketch_spine`). `pipe_tool`
  (`ops/loft_pipe.rs`) hands the frame to the kernel's `PipeLaw` and the
  corner to `PipeCorners` (`make_pipe_shell_with`), and extra sections to
  `make_pipe_sections`, the profile placed at the path's start and each
  section where it stands. A revolution up to a face whose plane holds its
  axis stops at one angle; any other face goes to `make_revolution_until`.
  A thickness's arc join is the kernel's `Join::Arc`.
- Hole threads: `wb_design/src/hole_tables.rs` holds the thread standards
  (ISO metric coarse and fine, UNC/UNF/UNEF, BSW/BSF, BSP G and Rc, NPT),
  their classes, the ISO 4762/10642 seats and the user's `hole_cuts.json`
  profiles (read once at start, copied into a hole when picked, so geometry
  never depends on the machine). A hole's `thread` is a `ThreadSpec`
  (standard, designation, class, hand); `metric_index` in old files
  deserializes into it. A threaded standard hole drills its tap diameter
  (a taper thread its minor diameter at the face, narrowing 1:16),
  clearances otherwise; "Modeled thread" also cuts the standard's groove
  (60° or 55°) along a helix out to the major diameter, along a cone for a
  taper (`thread_cut` in `wb_design/src/build/holes.rs`). A cosmetic thread
  (`cosmetic_thread`) draws a helix instead, a through hole's as long as
  the build measured its bore's wall with `extent_along`
  (`ShapeProbe::Bore`, nothing drawn without that answer), and its designation reaches
  the host through `BenchOutput::cosmetic_threads` (`ThreadCallout`, kept by
  `DocumentService::evaluate` as derived `Derived::cosmetic_threads`),
  which the parts list's Threads column, `app/annotations.rs`'s callouts
  and a STEP export's callouts (`export.rs::body_notes`) read. Drill points and
  counterdrill cones are kernel cone primitives cut at each centre.
- Threads on a face (`SolidOp::Thread`, `kernel_ogeom/src/ops/thread.rs`):
  the app finds the picked cylinder, reads its length with the kernel's
  `extent_along` to choose the starting end and clamp the length, and the
  kernel's `make_thread` cuts the groove (a floor a pitch's eighth wide,
  widened to hold `FaceThread::root_radius`'s arcs, the Whitworth-form
  standards' 0.137329 P; `far_flank_deg` leans one flank apart for a
  buttress form, which no standard in the table uses;
  the land what the flanks leave of the pitch), side, run-out and chamfer
  included. Its result carries the history the faces are named from; the
  groove as a tool (`cut` of the solid less the threaded one) is taken only
  for a pattern repeating the thread or its preview. A cosmetic one sits
  where the `ShapeProbe::RoundFace` answer says, a cylinder's or a cone's
  (its `taper`, the radius's growth along the axis), and its helix follows
  that radius. Ribs (`SolidOp::Rib`, `ops/rib.rs`): the kernel's
  `make_rib_with_web` builds the web, in the plane or along its normal
  (its ends carried into the walls they point at, or in the plane over
  shorter walls to their outer faces; every side the solid closes kept),
  and the chain fuses that web as the tool. Along the normal, the app turns
  its left and right thicknesses for a mirrored sketch plane.
  `docs/HOLES.md` is the user guide. Fill patterns (`ops/fill.rs`): the
  region's edge is laid on its plane as the points of its edges, and a copy
  is whole inside where the convex hull of the original's outline (points
  the app reads off the original's sketch or size) lies inside at the
  margin; with trimming, a copy whose centre, outline or outline's sides'
  middles reach inside is made and trimmed by the region swept along its
  normal, moved in by the margin with `offset_wire` (lines and arcs only).
  Each original's tool is built once and moved; copies whose hulls (of the
  tool's edges seen along the normal) meet are fused first, since a boolean
  takes only lumps standing apart, then all go in one boolean. On a face
  only its outer edge bounds the region, read from the solid as it stands
  where the pattern does (the view's dots, from the built solid).
