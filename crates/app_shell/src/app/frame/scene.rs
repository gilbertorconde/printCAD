//! The scene's submissions, built in parts for `build_scene_submission`.

use super::*;

impl PrintCadApp {
    /// What the visible features draw, and their profiles' regions.
    pub(super) fn sketch_submissions(
        &mut self,
        editing_feature: Option<core_document::FeatureId>,
    ) -> (Vec<BodySubmission>, Vec<BodySubmission>) {
        let palette = self.sketch_palette();
        let candidate = self.user_settings.rendering.visual_mode.colors().candidate;
        let mut region_meshes: Vec<BodySubmission> = Vec::new();
        let mut regions_seen: Vec<(core_document::FeatureId, usize)> = Vec::new();
        let picked_parts = self.session.selected_parts();
        let hovered_curve = self
            .session
            .hover
            .part
            .clone()
            .filter(|(_, part)| matches!(part, core_document::FeaturePart::Edge(_)));
        let sketch_meshes: Vec<BodySubmission> = self
            .registry
            .passive_geometries(&self.session.document, editing_feature)
            .into_iter()
            .map(|(feature_id, geometry)| {
                // Passive curves use the same state colours as the editor.
                let is_active = self.session.active_document_object == Some(feature_id)
                    || self.session.selection.tree
                        == Some(crate::contract::TreeItemId::Feature(feature_id));
                // Parts of it picked on their own leave the rest plain.
                let parts: &[core_document::FeaturePart] =
                    if self.session.active_document_object == Some(feature_id) {
                        &picked_parts
                    } else {
                        &[]
                    };
                let is_selected = is_active && parts.is_empty();
                // A curve under the cursor lights on its own, not its whole
                // sketch.
                let curve_lit = hovered_curve
                    .as_ref()
                    .is_some_and(|(f, _)| *f == feature_id);
                let in_path = self.session.hover.level
                    == Some(contract::SelectionLevel::Row(
                        contract::TreeItemId::Feature(feature_id),
                    ));
                let is_hovered = in_path
                    || (self.session.hover.feature == Some(feature_id) && !curve_lit)
                    || self.session.hover.tree
                        == Some(crate::contract::TreeItemId::Feature(feature_id));
                let plain = match geometry.tint {
                    core_document::PassiveTint::Plain => palette.geometry,
                    core_document::PassiveTint::External => palette.external,
                };
                let color = if is_selected && !in_path {
                    palette.selected
                } else if is_hovered {
                    candidate
                } else {
                    plain
                };
                // The tint participates in the cache revision so hover /
                // selection transitions actually re-upload the color.
                let state_bits = (is_selected as u64) | ((is_hovered as u64) << 1);
                // What it encloses, region by region, shaded see-through
                // behind its lines and meshed once per revision; a region
                // picked or under the cursor lit in its paint.
                let strongest = geometry
                    .regions
                    .iter()
                    .map(|r| r.opacity)
                    .fold(0.0_f32, f32::max);
                for (index, region) in geometry.regions.iter().enumerate() {
                    let key = (feature_id, index);
                    regions_seen.push(key);
                    let fresh = self
                        .scene_meshes
                        .regions
                        .get(&key)
                        .is_some_and(|(revision, _)| *revision == geometry.revision);
                    if !fresh {
                        use kernel_api::KernelQueries;
                        let mesh = kernel_ogeom::QUERIES
                            .profile_mesh(&region.profile)
                            .unwrap_or_default();
                        self.scene_meshes
                            .regions
                            .insert(key, (geometry.revision, Arc::new(mesh)));
                    }
                    let Some((_, mesh)) = self.scene_meshes.regions.get(&key) else {
                        continue;
                    };
                    if mesh.indices.is_empty() {
                        continue;
                    }
                    let part = region.part.as_ref();
                    let picked = part.is_some_and(|p| parts.contains(p));
                    let under_cursor = part.is_some_and(|p| {
                        self.session
                            .hover
                            .part
                            .as_ref()
                            .is_some_and(|(f, h)| *f == feature_id && h == p)
                    });
                    let (region_color, lit, state) = if picked {
                        (palette.selected, true, 3)
                    } else if under_cursor {
                        (candidate, true, 4)
                    } else {
                        (color, false, state_bits)
                    };
                    region_meshes.push(BodySubmission {
                        scalar: None,
                        id: Uuid::from_u128(
                            feature_id.0.as_u128() ^ REGION_ID_SALT ^ ((index as u128) << 64),
                        ),
                        revision: geometry.revision ^ (state << 61),
                        mesh: Arc::clone(mesh),
                        color: region_color,
                        highlight: if picked {
                            HighlightState::SelectedPaint
                        } else if under_cursor {
                            HighlightState::CandidatePaint
                        } else {
                            HighlightState::None
                        },
                        is_wireframe: false,
                        opacity: if lit {
                            (strongest * LIT_REGION_GAIN).min(1.0)
                        } else {
                            region.opacity
                        },
                        pickable: false,
                        on_top: false,
                        edge_color: None,
                        front_only: false,
                        vertex_colors: false,
                        instance: None,
                        section: Default::default(),
                    });
                }
                BodySubmission {
                    scalar: None,
                    id: feature_id.0,
                    revision: geometry.revision ^ (state_bits << 62),
                    mesh: Arc::new(geometry.mesh),
                    color,
                    highlight: if is_selected && !in_path {
                        HighlightState::SelectedPaint
                    } else if is_hovered {
                        HighlightState::CandidatePaint
                    } else if matches!(geometry.tint, core_document::PassiveTint::External) {
                        HighlightState::LinkedPaint
                    } else {
                        HighlightState::None
                    },
                    is_wireframe: false,
                    opacity: 1.0,
                    pickable: true,
                    on_top: false,
                    edge_color: None,
                    front_only: false,
                    vertex_colors: false,
                    instance: None,
                    section: Default::default(),
                }
            })
            .collect();
        // The curves picked on their own, over the feature's lines in the
        // selection paint, and the curve under the cursor in the hover
        // paint.
        let mut sketch_meshes = sketch_meshes;
        let part_lines = |feature_id: core_document::FeatureId,
                          part: &core_document::FeaturePart,
                          id: Uuid,
                          color: [f32; 3],
                          highlight| {
            let lines = self
                .registry
                .part_lines(&self.session.document, feature_id, part)?;
            let revision = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                for p in &lines.positions {
                    p.map(f32::to_bits).hash(&mut h);
                }
                h.finish()
            };
            Some(BodySubmission {
                scalar: None,
                id,
                revision,
                mesh: Arc::new(lines),
                color,
                highlight,
                is_wireframe: false,
                opacity: 1.0,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            })
        };
        if let Some(feature_id) = self.session.active_document_object {
            for (index, part) in picked_parts.iter().enumerate() {
                let id = Uuid::from_u128(
                    feature_id.0.as_u128() ^ PART_LINES_ID_SALT ^ ((index as u128) << 64),
                );
                sketch_meshes.extend(part_lines(
                    feature_id,
                    part,
                    id,
                    palette.selected,
                    HighlightState::SelectedPaint,
                ));
            }
        }
        if let Some((feature_id, part)) = &hovered_curve {
            let picked = self.session.active_document_object == Some(*feature_id)
                && picked_parts.contains(part);
            if !picked {
                let id = Uuid::from_u128(feature_id.0.as_u128() ^ HOVERED_LINES_ID_SALT);
                sketch_meshes.extend(part_lines(
                    *feature_id,
                    part,
                    id,
                    candidate,
                    HighlightState::CandidatePaint,
                ));
            }
        }

        self.scene_meshes
            .regions
            .retain(|id, _| regions_seen.contains(id));
        (sketch_meshes, region_meshes)
    }

    /// Every visible body as drawn: its look, its shared or textured mesh
    /// and its section; the print layout's copies while that task is open.
    pub(super) fn body_submissions(&mut self, wireframe: bool) -> Vec<BodySubmission> {
        // Imported geometry (e.g. STEP files) becomes regular renderable bodies.
        // The body id from the document is reused so picking/selection stays
        // stable, and the document's revision counter is forwarded to the
        // renderer so panning/orbiting never re-uploads the static mesh.
        let scene_clip = self.scene_clip();
        let section = self.session.view.section.clone();
        let solid_caps = self.user_settings.rendering.solid_section_caps;
        let previewing = self
            .session
            .hover
            .through
            .as_ref()
            .is_some_and(|p| p.previewing());
        let mut imported_meshes: Vec<BodySubmission> = self
            .session
            .document
            .derived()
            .imported_geometries()
            .filter(|(body_id, _)| {
                self.session.tools.temporary.shows(**body_id)
                    && self
                        .session
                        .document
                        .imported_body_effective_visible(**body_id)
            })
            .map(|(body_id, geometry)| {
                // Selection is painted by the overlay below, never by a
                // tint; hover brightens, and a peer's selection tints
                // subordinate to it, so your own interaction always wins.
                let is_hovered = !previewing
                    && self.session.tools.similar.is_none()
                    && (self.session.hover.body == Some(body_id.0)
                        || crate::app::breadcrumb::lights_body(
                            &self.session.document,
                            self.session.hover.level,
                            *body_id,
                        ));
                let is_peer_selected = self
                    .session
                    .connection
                    .peer_presence
                    .values()
                    .any(|p| p.selected_body == Some(body_id.0));
                let entry = self.session.document.body(*body_id);
                let highlight = if is_hovered {
                    HighlightState::Hovered
                } else if is_peer_selected {
                    HighlightState::PeerSelected
                } else if entry.is_some_and(|b| b.copy_of.is_some() || b.link.is_some()) {
                    HighlightState::LinkedPaint
                } else {
                    HighlightState::None
                };
                // A look the user chose wins over the material the body
                // came with; a chosen colour also drops the per-vertex
                // colours, which would tint it.
                let chosen = entry.and_then(|b| b.display);
                let pickable = !entry.is_some_and(|b| b.unselectable);
                let face_colors = entry.map(|b| b.face_colors.as_slice()).unwrap_or(&[]);
                let use_vertex_albedo = chosen.is_none()
                    && geometry.mesh.colors.len() == geometry.mesh.positions.len()
                    && !geometry.mesh.colors.is_empty();
                let base_color = match chosen {
                    Some(display) => display.color,
                    None if use_vertex_albedo => [1.0, 1.0, 1.0],
                    None => core_document::BodyDisplay::default().color,
                };
                let opacity = chosen.map(|d| d.opacity.clamp(0.05, 1.0)).unwrap_or(1.0);
                // A textured body draws its textured mesh, the last one
                // made while a newer is being made. It is in the body's
                // own frame, drawn moved where the body sits.
                let pressed = self
                    .session
                    .drawn
                    .textured
                    .get(body_id)
                    .and_then(|p| p.made.as_ref());
                let textured = pressed.is_some();
                let (shown, shown_revision) = match pressed {
                    Some((key, mesh)) => (Arc::clone(mesh), *key),
                    None => (Arc::clone(&geometry.mesh), geometry.revision),
                };
                // A mesh body shaded otherwise than as meshed draws its
                // triangles reshaded, made once per change.
                let shading = entry.map(|b| b.shading).unwrap_or_default();
                let (shown, shown_revision) = if textured
                    || shading == core_document::Shading::AsMeshed
                    || !self.session.document.is_mesh_body(*body_id)
                {
                    (shown, shown_revision)
                } else {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    shown_revision.hash(&mut hasher);
                    format!("{shading:?}").hash(&mut hasher);
                    let key = hasher.finish();
                    let mesh = match self.session.drawn.shaded.get(body_id) {
                        Some((k, mesh)) if *k == key => Arc::clone(mesh),
                        _ => {
                            let crease = match shading {
                                core_document::Shading::Smooth { crease_deg } => Some(crease_deg),
                                _ => None,
                            };
                            let mesh = Arc::new(crate::app::shading::reshade(&shown, crease));
                            self.session
                                .drawn
                                .shaded
                                .insert(*body_id, (key, Arc::clone(&mesh)));
                            mesh
                        }
                    };
                    (mesh, key)
                };
                // Faces coloured on their own: the mesh with those colours
                // in it, the rest in the body's, made once per change.
                let (mesh, revision, color) = if face_colors.is_empty() {
                    (shown, shown_revision, base_color)
                } else {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    shown_revision.hash(&mut hasher);
                    for c in face_colors {
                        (c.face.name, c.face.index, c.color.map(f32::to_bits)).hash(&mut hasher);
                    }
                    chosen.map(|d| d.color.map(f32::to_bits)).hash(&mut hasher);
                    let key = hasher.finish();
                    let cached = self
                        .session
                        .drawn
                        .face_colored
                        .get(body_id)
                        .filter(|(k, _)| *k == key)
                        .map(|(_, m)| Arc::clone(m));
                    let mesh = cached.unwrap_or_else(|| {
                        // A body's own colours stay where no chosen colour
                        // covers them.
                        let base = if chosen.is_some() {
                            let mut plain = (*shown).clone();
                            plain.colors.clear();
                            core_document::mesh_with_face_colors(&plain, face_colors, base_color)
                        } else {
                            core_document::mesh_with_face_colors(&shown, face_colors, base_color)
                        };
                        let mesh = Arc::new(base);
                        self.session
                            .drawn
                            .face_colored
                            .insert(*body_id, (key, Arc::clone(&mesh)));
                        mesh
                    });
                    (mesh, key, [1.0, 1.0, 1.0])
                };
                // A linked copy drawn as its source's mesh is (no face
                // coloured, no texture, not mirrored) draws the mesh it
                // shares with the source, moved where it sits: the GPU
                // holds that mesh once for every copy. A textured body
                // draws its pressed mesh alike, which a source and its
                // copies share when their textures are the same.
                let shared = if textured {
                    Some(Arc::clone(&mesh))
                } else if face_colors.is_empty() {
                    shared_mesh(&self.session.document, *body_id)
                } else {
                    None
                };
                let (mesh, revision, instance) = match shared {
                    Some(shared) => {
                        let ptr = Arc::as_ptr(&shared) as usize;
                        let key = self
                            .session
                            .drawn
                            .shared_meshes
                            .entry(ptr)
                            .or_insert_with(|| (Arc::downgrade(&shared), Uuid::new_v4()))
                            .1;
                        let transform = self.session.document.body_placement(*body_id).matrix();
                        (
                            shared,
                            0,
                            Some(render_wgpu::MeshInstance { key, transform }),
                        )
                    }
                    None => (mesh, revision, None),
                };
                // Under the clipping plane, an open mesh shows its inside
                // as the shell it is; a closed one is capped. A body the
                // toolbar's section leaves whole is neither.
                let uncut = scene_clip.is_some()
                    && view_camera::section::clip_for(scene_clip, section.as_ref(), *body_id)
                        .is_none();
                let open = !uncut && {
                    let closed = match self.session.drawn.closed.get(body_id) {
                        Some((at, closed)) if *at == geometry.revision => *closed,
                        _ => {
                            let closed = crate::scans::closes(&geometry.mesh);
                            self.session
                                .drawn
                                .closed
                                .insert(*body_id, (geometry.revision, closed));
                            closed
                        }
                    };
                    !closed
                };
                BodySubmission {
                    scalar: None,
                    id: body_id.0,
                    revision,
                    mesh,
                    color,
                    opacity,
                    highlight,
                    is_wireframe: wireframe,
                    pickable,
                    on_top: false,
                    edge_color: None,
                    front_only: false,
                    vertex_colors: false,
                    instance,
                    section: render_wgpu::SectionLook {
                        open,
                        hatch: None,
                        uncut,
                        solid: solid_caps,
                    },
                }
            })
            .collect();
        // Where several closed bodies are cut, each cap hatches at its own
        // angle, so nested parts read apart; a solid cap hatches whatever
        // the count, as a section of material does.
        if self.frame_submission.clip_plane.is_some() {
            let capped: Vec<usize> = (0..imported_meshes.len())
                .filter(|i| {
                    let look = imported_meshes[*i].section;
                    !look.open && !look.uncut
                })
                .collect();
            if capped.len() > 1 || solid_caps {
                const ANGLES: [f32; 4] = [0.785, -0.785, 0.262, -1.309];
                for (n, i) in capped.into_iter().enumerate() {
                    imported_meshes[i].section.hatch = Some(ANGLES[n % ANGLES.len()]);
                }
            }
        }
        // A shared mesh no copy draws any more is let go.
        self.session
            .drawn
            .shared_meshes
            .retain(|_, (mesh, _)| mesh.strong_count() > 0);
        // What a pick's triangle numbers: each body drawn with the
        // document's mesh, or a copy of it in its order with faces
        // coloured; a textured body's triangles are split.
        self.session.drawn.meshes.clear();
        for submitted in &imported_meshes {
            let body = core_document::BodyId(submitted.id);
            let textured = self
                .session
                .drawn
                .textured
                .get(&body)
                .is_some_and(|p| p.made.is_some());
            if let Some(geometry) = self.session.document.derived().imported_geometry(body)
                && !textured
            {
                self.session
                    .drawn
                    .meshes
                    .insert(submitted.id, (submitted.revision, geometry.revision));
            }
        }
        // While the Print layout task is open the scene is the layout: the
        // copies on the bed, drawn but not picked, the bodies left where
        // they are.
        if let Some(shown) = &self.session.tools.print_layout {
            let document = &self.session.document;
            imported_meshes = shown
                .layout
                .pieces
                .iter()
                .zip(&shown.preview)
                .map(|(piece, (id, mesh))| BodySubmission {
                    scalar: None,
                    id: *id,
                    revision: shown.key,
                    mesh: Arc::clone(mesh),
                    color: document
                        .body(piece.body)
                        .and_then(|b| b.display)
                        .unwrap_or_default()
                        .color,
                    opacity: 1.0,
                    highlight: HighlightState::None,
                    is_wireframe: wireframe,
                    pickable: false,
                    on_top: false,
                    edge_color: None,
                    front_only: false,
                    vertex_colors: false,
                    instance: None,
                    section: Default::default(),
                })
                .collect();
        }
        imported_meshes
    }

    /// The handles and readouts drawn over the scene: the selection box,
    /// the clipping plane's and the array's handles, the measurement and
    /// peers' cursors.
    pub(super) fn overlay_handles(&mut self, data: &mut ViewportData) {
        let screen_space_labels = &mut data.labels;
        let palette = self.sketch_palette();

        // The selection box being dragged, in the colour the sketcher's
        // box draws in.
        if let Some(drag) = self.session.gestures.boxed() {
            data.overlays.extend(drag.outline(palette.preview));
        }
        data.overlays.extend(self.mark_outline(palette.preview));

        // The clipping plane's handle, an arrow along its normal.
        if let Some(handle) = self.section_handle() {
            let hot = self.section_handle_hot(&handle);
            let (lines, marks, label) = handle.drawn(hot, self.session.document.display_unit());
            data.overlays.extend(lines);
            data.marks.extend(marks);
            screen_space_labels.push(label);
        }

        // The array task's spacing handle on its row's first copy.
        if let Some(handle) = self.array_handle() {
            let hot = self.array_handle_hot(&handle);
            let (lines, marks, label) = handle.drawn(hot, self.session.document.display_unit());
            data.overlays.extend(lines);
            data.marks.extend(marks);
            screen_space_labels.push(label);
        }

        // The last pin of a hover preview is a candidate, not a saved pick.
        if let Some(active) = &self.session.tools.measure
            && !self.display_placements_active()
        {
            let preview = self.session.tools.measurements.preview();
            let chain = preview.unwrap_or(active);
            let color = self.user_settings.rendering.visual_mode.colors().candidate;
            let vp = self.session.view.camera.viewport_info();
            let vp = (vp.0 as u32, vp.1 as u32, vp.2, vp.3);
            let side = self.side_pane_view(vp);
            let project = |i: usize, point: [f32; 3]| match (&side, chain.picks[i].body()) {
                (Some(side), Some(body)) if side.bodies.contains(&body.0) => {
                    core_document::runtime::world_to_viewport(side.view_proj, vp, point)
                        .map(|(x, y)| (x + side.offset.0, y + side.offset.1))
                }
                _ => self
                    .session
                    .view
                    .camera
                    .world_to_viewport(Vec3::from_array(point)),
            };
            let px: Vec<_> = chain
                .picks
                .iter()
                .enumerate()
                .map(|(i, reading)| project(i, reading.pick.point()))
                .collect();
            let [r, g, b, _] = ui_kit::tokens::ACCENT.to_normalized_gamma_f32();
            let (marks, labels) = core_document::numbered_pins(
                px[..active.picks.len()]
                    .iter()
                    .enumerate()
                    .filter_map(|(i, at)| at.map(|(x, y)| ([x, y], i + 1))),
                [r, g, b],
                self.pixels_per_point(),
            );
            data.marks.extend(marks);
            screen_space_labels.extend(labels);
            if preview.is_some()
                && let Some(Some((x, y))) = px.last()
            {
                let [r, g, b, _] = ui_kit::tokens::WARNING.to_normalized_gamma_f32();
                let (marks, labels) = core_document::numbered_pins(
                    std::iter::once(([*x, *y], px.len())),
                    [r, g, b],
                    self.pixels_per_point(),
                );
                data.marks.extend(marks);
                screen_space_labels.extend(labels);
            }
            for pair in px.windows(2) {
                if let [Some(pa), Some(pb)] = pair {
                    data.overlays.push(core_document::ScreenSpaceOverlay::new(
                        [pa.0, pa.1],
                        [pb.0, pb.1],
                        color,
                        1.5,
                    ));
                }
            }
        }

        // Peers' cursors: a named marker where each other editor points.
        // Same projection the overlays use; a cursor behind the camera or
        // outside the model simply has no marker this frame.
        for state in self.session.connection.peer_presence.values() {
            let Some(world) = state.cursor_world else {
                continue;
            };
            let Some((x, y)) = self
                .session
                .view
                .camera
                .world_to_viewport(Vec3::new(world[0], world[1], world[2]))
            else {
                continue;
            };
            screen_space_labels.push(
                core_document::ScreenSpaceLabel::new(
                    [x, y - 14.0],
                    format!("⯆ {}", state.display_name),
                    [0.35, 0.75, 0.95],
                    12.0,
                )
                .pill(),
            );
        }
    }

    /// The selection and hover paints, each recorded in `overlay_bodies`.
    pub(super) fn selection_paints(&mut self, all_meshes: &mut Vec<BodySubmission>) {
        // The selection overlay, in the selection paint at the chosen
        // opacity: a selected face is its own triangles, slightly lifted off
        // the surface; a selected body is the whole body's mesh again,
        // drawn over itself.
        let paint = self.user_settings.rendering.selection_paint();
        let candidate = self.user_settings.rendering.visual_mode.colors().candidate;
        let opacity = self
            .user_settings
            .rendering
            .selection_opacity
            .min(settings::MAX_SELECTION_OPACITY);
        // Each paint's submission by the body it is drawn for, so it draws
        // in that body's pane of a split view.
        let mut overlay_bodies: Vec<(Uuid, Uuid)> = Vec::new();
        if let Some(similar) = &self.session.tools.similar {
            similar.draw(
                all_meshes,
                &mut overlay_bodies,
                [self.overlay_ids.face_hover, self.overlay_ids.edge_hover],
                [paint, candidate],
            );
            self.finish_paints(all_meshes, overlay_bodies);
            return;
        }
        // The faces Ctrl added before the last, each in a slot of its own.
        for (i, picked) in self.session.selection.earlier_faces.iter().enumerate() {
            let face = &picked.highlight;
            let (hi, lo) = face.body.as_u64_pair();
            let id = Uuid::from_u128(self.overlay_ids.face_highlight.as_u128() ^ (i as u128 + 1));
            overlay_bodies.push((id, face.body));
            all_meshes.push(BodySubmission {
                scalar: None,
                id,
                revision: face.revision ^ hi ^ lo ^ (u64::from(face.face.unwrap_or(0)) << 32),
                mesh: Arc::clone(&face.mesh),
                color: paint,
                opacity,
                highlight: HighlightState::SelectedPaint,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        }
        if let Some(face) = &self.session.selection.face_highlight {
            overlay_bodies.push((self.overlay_ids.face_highlight, face.body));
            all_meshes.push(BodySubmission {
                scalar: None,
                id: self.overlay_ids.face_highlight,
                revision: face.revision,
                mesh: Arc::clone(&face.mesh),
                color: if self.session.hover.level
                    == Some(contract::SelectionLevel::Face(
                        core_document::BodyId(face.body),
                        face.face,
                    )) {
                    candidate
                } else {
                    paint
                },
                opacity,
                highlight: HighlightState::SelectedPaint,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        } else if let Some(geometry) = self
            .session
            .selection
            .whole_body()
            // A body showing a feature's preview is not painted over: the
            // preview is what it shows.
            .filter(|id| {
                !self
                    .session
                    .builds
                    .previews
                    .contains_key(&core_document::BodyId(*id))
            })
            .and_then(|id| {
                self.session
                    .document
                    .derived()
                    .imported_geometry(core_document::BodyId(id))
            })
        {
            // One slot serves every body; the body's id in the revision
            // keeps two bodies at the same revision from sharing buffers.
            let selected = self.session.selection.body.unwrap_or_default();
            overlay_bodies.push((self.overlay_ids.body_highlight, selected));
            let (hi, lo) = selected.as_u64_pair();
            all_meshes.push(BodySubmission {
                scalar: None,
                id: self.overlay_ids.body_highlight,
                revision: geometry.revision ^ hi ^ lo,
                mesh: Arc::clone(&geometry.mesh),
                color: paint,
                opacity,
                highlight: HighlightState::SelectedPaint,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        }

        // The bodies a box took beside the last, each in a slot of its own.
        for (i, body) in self.session.selection.earlier_bodies.iter().enumerate() {
            let id = core_document::BodyId(*body);
            if self.session.builds.previews.contains_key(&id) {
                continue;
            }
            let Some(geometry) = self.session.document.derived().imported_geometry(id) else {
                continue;
            };
            let (hi, lo) = body.as_u64_pair();
            let slot = Uuid::from_u128(self.overlay_ids.body_highlight.as_u128() ^ (i as u128 + 1));
            overlay_bodies.push((slot, *body));
            all_meshes.push(BodySubmission {
                scalar: None,
                id: slot,
                revision: geometry.revision ^ hi ^ lo,
                mesh: Arc::clone(&geometry.mesh),
                color: paint,
                opacity,
                highlight: HighlightState::SelectedPaint,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        }

        // Tree and path rows share the maker's faces. A tree row without
        // face attribution falls back to the visible, unselected body.
        let row_paint = self.session.hovered_maker().or_else(|| {
            let body = self.tree_hovered_body()?;
            if self.session.selection.body == Some(body.0)
                || self.session.builds.previews.contains_key(&body)
            {
                return None;
            }
            let geometry = self.session.document.derived().imported_geometry(body)?;
            let (hi, lo) = body.0.as_u64_pair();
            Some((
                body,
                Arc::clone(&geometry.mesh),
                geometry.revision ^ hi ^ lo,
            ))
        });
        if let Some((body, mesh, revision)) = row_paint {
            overlay_bodies.push((self.overlay_ids.tree_hover, body.0));
            all_meshes.push(BodySubmission {
                scalar: None,
                id: self.overlay_ids.tree_hover,
                revision,
                mesh,
                color: candidate,
                opacity: opacity * 0.5,
                highlight: HighlightState::CandidatePaint,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        }

        // The ray's candidate has its own paint, independent of the GPU
        // hover. Lines draw through the faded bodies; faces draw on top.
        let preview = self.session.hover.through.as_ref().and_then(|p| p.paint());
        if let Some((body, mesh, revision)) = preview {
            let lines = mesh.indices.is_empty();
            let slot = self.overlay_ids.face_hover;
            overlay_bodies.push((slot, body.0));
            all_meshes.push(BodySubmission {
                scalar: None,
                id: slot,
                revision,
                mesh: Arc::clone(mesh),
                color: candidate,
                opacity: if lines { 1.0 } else { 0.55 },
                highlight: HighlightState::CandidatePaint,
                is_wireframe: false,
                pickable: false,
                on_top: !lines,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        }

        // The hovered face, translucent in the hover paint, unless it is the
        // selected face already.
        if let Some(hover) = &self.session.hover.face
            && preview.is_none()
            && self.session.tools.measure.is_none()
            && self.session.hover.edge.is_none()
            && self.session.view.pick_filter.faces()
            && !self
                .session
                .selection
                .face_highlight
                .iter()
                .chain(
                    self.session
                        .selection
                        .earlier_faces
                        .iter()
                        .map(|p| &p.highlight),
                )
                .any(|f| f.body == hover.body && f.face == Some(hover.face))
        {
            let (hi, lo) = hover.body.as_u64_pair();
            overlay_bodies.push((self.overlay_ids.face_hover, hover.body));
            all_meshes.push(BodySubmission {
                scalar: None,
                id: self.overlay_ids.face_hover,
                revision: hover.revision ^ hi ^ lo ^ (u64::from(hover.face) << 32),
                mesh: Arc::clone(&hover.mesh),
                color: candidate,
                opacity: opacity * 0.5,
                highlight: HighlightState::CandidatePaint,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                section: Default::default(),
            });
        }

        // The hovered edge and the picked edges, drawn as line bodies over
        // the outline in the hover and selection paints.
        if let Some(hit) = &self.session.hover.edge
            && preview.is_none()
            && self.session.tools.measure.is_none()
            && !self
                .session
                .selection
                .edges
                .iter()
                .any(|s| s.body == hit.body && s.edge == hit.edge)
            && let Some(mut submission) = crate::app::edges::highlight_submission(
                self,
                self.overlay_ids.edge_hover,
                hit.body,
                &[hit.edge],
                candidate,
            )
        {
            submission.highlight = HighlightState::CandidatePaint;
            overlay_bodies.push((self.overlay_ids.edge_hover, hit.body));
            all_meshes.push(submission);
        }
        let mut by_body: std::collections::BTreeMap<uuid::Uuid, Vec<u32>> = Default::default();
        for hit in &self.session.selection.edges {
            if self.session.hover.level
                == Some(contract::SelectionLevel::Edge(
                    core_document::BodyId(hit.body),
                    hit.edge,
                ))
            {
                if let Some(mut submission) = crate::app::edges::highlight_submission(
                    self,
                    self.overlay_ids.tree_hover,
                    hit.body,
                    &[hit.edge],
                    candidate,
                ) {
                    submission.highlight = HighlightState::CandidatePaint;
                    overlay_bodies.push((submission.id, hit.body));
                    all_meshes.push(submission);
                }
                continue;
            }
            by_body.entry(hit.body).or_default().push(hit.edge);
        }
        for (i, (body, edges)) in by_body.iter().enumerate() {
            // One slot per body: its id folded into the submission id.
            let id = uuid::Uuid::from_u64_pair(
                self.overlay_ids.edge_select.as_u64_pair().0 ^ body.as_u64_pair().0,
                self.overlay_ids
                    .edge_select
                    .as_u64_pair()
                    .1
                    .wrapping_add(i as u64),
            );
            if let Some(mut submission) =
                crate::app::edges::highlight_submission(self, id, *body, edges, paint)
            {
                submission.highlight = HighlightState::SelectedPaint;
                overlay_bodies.push((id, *body));
                all_meshes.push(submission);
            }
        }
        if !self.display_placements_active() {
            if let Some(fit) = &self.session.tools.fit {
                fit.draw(
                    all_meshes,
                    &mut overlay_bodies,
                    self.user_settings.rendering.preview_color,
                );
            }
            self.measure_paints(all_meshes, &mut overlay_bodies);
        }
        self.finish_paints(all_meshes, overlay_bodies);
    }

    fn finish_paints(
        &mut self,
        all_meshes: &mut Vec<BodySubmission>,
        mut overlay_bodies: Vec<(Uuid, Uuid)>,
    ) {
        let filter = &self.session.tools.temporary;
        if filter.active() && !overlay_bodies.is_empty() {
            all_meshes.retain(|mesh| {
                !overlay_bodies.iter().any(|(slot, body)| {
                    *slot == mesh.id && !filter.shows(core_document::BodyId(*body))
                })
            });
            overlay_bodies.retain(|(_, body)| filter.shows(core_document::BodyId(*body)));
        }
        // A paint over a body the section leaves whole is left whole too.
        if self.frame_submission.clip_plane.is_some() {
            for (slot, body) in &overlay_bodies {
                if self.clip_of(core_document::BodyId(*body)).is_none()
                    && let Some(paint) = all_meshes.iter_mut().find(|m| m.id == *slot)
                {
                    paint.section.uncut = true;
                }
            }
        }
        self.session.drawn.overlay_bodies = overlay_bodies;
    }
}
