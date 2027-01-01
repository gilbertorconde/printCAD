# Measure

Reading sizes, distances and angles off the model, and a body's volume,
mass and inertia.

The **Inspect** menu holds every check in one place: the measure tool and
the clipping plane, then each workbench's checks under its name (the
Assembly's interference and mass, the Surface workbench's continuity,
curvature map and zebra stripes). A check of another workbench switches
to it and starts the check.

## The measure tool

Choose the **Measure** caliper on the view toolbar or **Inspect › Measure**.
Start in **Auto**. Click a feature, then pause over another one to preview
the result in amber. Click to keep it. Blue marks show the picks already
made. Move the pointer off the model to see just the confirmed result.
Pan, orbit and zoom still work ([Camera](CAMERA.md)). Press Escape or
choose the caliper again to put the tool away.

![Measuring two holes on a mounting plate](images/measure-spacing.png)

Drag the card aside or drag a dimension label to move it without changing
the measurement. Click a label to copy its value. Hover over a dimension
to see what it belongs to.

### Picking precisely

An edge within reach takes priority, then a datum, a face and finally the
point clicked. At the end of a straight edge you can pick the vertex.
Press **Tab** while pointing at the model to cycle through the available
candidates. These include straight-edge endpoints and midpoints, circle
centers, the area center of a face's triangles, a point projected onto a
cylinder axis, the point under the cursor and CAD faces behind it. Check
the highlighted geometry and snap label before clicking. A center can lie
outside the material, for instance in the hole of a ring.

Each pick is pinned with a dot numbered 1, 2, 3… in the order picked, the
same size on screen at any zoom. In split view, pins stay in their own
panes. The solid line follows the picks in order.

Pick on one body or across bodies, including open surfaces. On a mesh,
an edge is a drawn boundary or crease segment, and a patch is the flat
area connected across triangle edges. A gap, a fold or a shared corner
alone does not join two areas. Where an import identifies whole faces and
edges, a pick covers the whole named face or edge, even on a curve.

The tool uses exact shapes where available. **Mesh patch** and **Mesh
edge** identify triangle and outline measurements, not the original
smooth surface or curve. No closed volume or conversion to a solid is
required for measuring a face or edge.

### One pick

| Pick | Reads |
| --- | --- |
| Straight edge | Length |
| Circular edge | Radius, diameter and length |
| Flat face | Area |
| Cylinder or sphere face | Area, radius and diameter |
| Cone face | Area, half angle and cone angle |
| Torus face | Area, major radius, minor radius and tube diameter |
| Datum point or coordinate system | Its name and position |
| Datum plane or line | Its name |
| Point | Its X, Y and Z |

### Two picks

The second pick is measured against the first:

- **Picked points** measures between the click locations and shows the
  signed X, Y and Z differences. **Plane separation** measures square
  across parallel planes, even when their finite faces don't overlap.
  A point against a plane or axis reads the perpendicular distance.
- **Least distance** is the shortest distance between the selected
  finite shapes, not their infinite planes or the two click positions.
  For example, two disjoint faces in the same plane have zero plane
  separation but can have a nonzero gap. The kernel computes the
  closest points in the background.
- **Axis distance** when both have an axis: a round face, a circular edge
  or a datum line.
- For a cylinder parallel to a plane, **Axis to plane** uses its centerline.
  **Cylinder to plane** subtracts the radius when the plane is outside the
  cylinder. Use **Least distance** for the trimmed faces.
- **Angle** when both have a direction: a straight edge's, a circle's or
  a round face's axis, a flat face's normal, a datum plane's normal or a
  datum line's direction. **Angle to plane** is 0° for a parallel line
  and 90° for a perpendicular one.

### Chains

Picks run on in a chain: each new pick is measured against the one before
it. With three or more picks, choose any two numbered entries in the
card to compare them without changing the chain or its totals:

- **Path**: the length of the line through every pick.
- **Total length** adds the picked edges, even in a mixed chain.
- **Total area** adds the picked faces and patches.

**Remove last** undoes one pick. **Clear** or clicking empty space
clears the chain without putting the tool away.

### Choosing a measurement

**Auto** chooses a reading from the geometry. Change the mode in the card
to ask for a particular result without picking again.

| Mode | What to pick |
| --- | --- |
| Distance | Two shapes for the closest points, or two point snaps. The X, Y and Z differences are projections onto the document axes. |
| Angle | Two directions, or three points with the vertex in the middle. |
| Diameter | A circular edge or a round surface. Expand Details for radius. |
| Path | A series of points or edges. |
| Area | Faces, a closed chain of straight edges, or the corners of a planar polygon in order. |
| Thickness | A surface, away from a corner. The probe runs inward along the normal. |
| Clearance | One face or edge on each of two bodies. This compares the bodies, not just the picked parts. |
| Bounds | A body. The three dimensions are aligned with the document axes. |

### Checking a print

Use **Thickness** for a local reading through the material. A wall map
samples the body at mesh vertices. Its threshold starts at the active printer's
minimum wall. Adjust it here in millimetres for a local check. Changing the
profile's wall limit replaces the local threshold and recalculates the map.
Red is below 90% of the threshold, amber is at the threshold, and green
is above 110%. Gray means no measurement, not zero thickness. A small
thin spot between samples can be missed.

**Clearance** reports separate, touching or intersecting bodies, including
one inside the other. On open geometry, a surface gap does not establish
whether there is a material overlap. The card marks this as unknown.

![Wall thickness on the selected part](images/measure-thickness.png)

**Bounds** checks the size against the configured printer's build
volume. It tests whether the part fits after translation in its current
orientation, not the current location on the bed or a rotated arrangement.

### Keeping measurements

Choose **Pin** to leave a dimension in the viewport and start another.
Hide or show the pins together. The history lets you return to a reading,
copy it, pin it or remove it. The tab keeps up to 24 unpinned readings
plus its pins. These are working measurements, not saved annotations.
When a body changes, a measurement follows the geometry it can identify.
If a reference is lost, the history flags it rather than showing the old
number as current.

### Units and reuse

Choose **Doc** to follow the document unit or override it with mm,
cm, m, in or ft. The document saves this unit choice. Decimal precision
affects display and copying, not the value used by a formula.
Copy the number alone or with its unit from the card.

Open **…** beside a confirmed reading. **Create parameter** stores an
editable snapshot in a variable set. **Create reference** stores a live
dimension for supported geometry, such as a hole diameter or a distance
between parallel faces. Both copy the formula name to the clipboard.
For example, use `Reference.value + 0.2 mm` on a different body.
Formulas cannot drive the geometry they measure, even through a variable.
See [Variables and formulas](VARIABLES.md).

For **Send to field**, first focus an editable length or angle field.
Leave it visible while measuring. The field must accept the quantity;
this action does not replace an existing formula.

## Quick measure in the status bar

The status bar can show what the selection measures, without the tool:
right-click the bar and turn on **Quick measure** (it starts off). Select
faces and edges as usual ([Editing](EDITING.md)) and the bar reads them
as the tool would: one face's area and sizes, the least distance between
two exact parts, angles and totals. The bar shows the
first lines; hovering it shows them all. It reads in the document's unit.

## Mass of the selection

With bodies selected (in the view, several with Ctrl or a box, or a
body, part or component in the tree), the status bar shows their mass
and volume together, and follows the selection. The material name beside
them picks what the mass is reckoned in, from the same list as a body's
Appearance material (PLA at start); a body with a material of its own is
weighed at that. A figure taken from a mesh starts with ≈. Right-click
the bar to turn **Mass** off.

## The Physical group

The property panel's Physical group measures the body it shows: its
**Volume**, **Surface area** and centre of mass (**Centre X**, **Y**,
**Z**), and its **Mass** once the body has a material. A figure taken
from the body's mesh rather than its exact shape starts with ≈.

Below them is the body's inertia. **Inertia about** chooses what it is
taken about:

- **Centre of mass** (the default) or **Origin**: the inertia tensor
  (Ixx, Iyy, Izz, Ixy, Ixz, Iyz) on the world's axes, then the principal
  moments I1 to I3, smallest first, each with its axis.
- **X axis**, **Y axis**, **Z axis**, an edge picked in the view
  (**Picked edge**, or **Picked edge's axis** for a round one), a round
  face's axis (**Picked face's axis**), or a datum line: the **Moment**
  about that line and the **Gyration radius**, how far from the line the
  whole mass would turn alike.
- A datum point or coordinate system, by name: the tensor and principal
  moments about that point.

With a material the moments are the mass's, in g times the unit squared;
without one they are the volume's at unit density, in the unit to the
fifth.

For a whole assembly, the Assembly's **Mass and centre of mass** tool
weighs every visible body and gives the assembly's principal moments of
inertia about its centre of mass ([Assembly](ASSEMBLY.md)).
