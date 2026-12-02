//! A mesh body of several loose pieces split into one mesh body per
//! piece: each takes its piece's triangles as its own mesh, the body
//! split's placement and look, and stands where the body stood, which is
//! hidden. One undoable change.

use super::*;

/// The pieces of `mesh` as the kernel reads them
/// ([`kernel_api::KernelQueries::mesh_pieces`]: joined across every shared
/// edge whichever way its triangles wind, so a patch of a scan's faces
/// turned the wrong way stays with what it is attached to), each a mesh of
/// its own. Normals and colours go with their vertices.
pub fn pieces(
    kernel: &dyn kernel_api::KernelQueries,
    mesh: &TriMesh,
) -> Result<Vec<TriMesh>, String> {
    let normals = mesh.normals.len() == mesh.positions.len();
    let colors = mesh.colors.len() == mesh.positions.len();
    let triangles = mesh.indices.as_chunks::<3>().0;
    let members = kernel.mesh_pieces(mesh).map_err(|e| e.to_string())?;
    Ok(members
        .into_iter()
        .map(|members| {
            let mut piece = TriMesh::default();
            let mut renumbered: std::collections::HashMap<u32, u32> = Default::default();
            for t in members {
                for v in triangles[t as usize] {
                    let at = *renumbered.entry(v).or_insert_with(|| {
                        piece.positions.push(mesh.positions[v as usize]);
                        if normals {
                            piece.normals.push(mesh.normals[v as usize]);
                        }
                        if colors {
                            piece.colors.push(mesh.colors[v as usize]);
                        }
                        (piece.positions.len() - 1) as u32
                    });
                    piece.indices.push(at);
                }
            }
            piece
        })
        .collect())
}

/// Split `body`'s mesh as it is drawn now, its history applied, into one
/// new mesh body per piece, named after it and numbered from 1, each
/// placed and drawn as it is; `body` is hidden. The new bodies, in the
/// order of `pieces`.
pub(crate) fn split(
    ctx: &mut WorkbenchRuntimeContext,
    body: BodyId,
) -> Result<Vec<BodyId>, CommandError> {
    let (drawn, _) = ctx
        .document
        .derived()
        .local_geometry(body)
        .ok_or_else(|| CommandError::failed("the scan has no mesh"))?;
    let kernel = ctx
        .kernel
        .ok_or_else(|| CommandError::failed("no kernel to read the mesh with"))?;
    let pieces = pieces(kernel, &drawn).map_err(CommandError::failed)?;
    if pieces.len() < 2 {
        return Err(CommandError::failed(
            "the mesh is one piece: there is nothing to split",
        ));
    }
    let source = ctx
        .document
        .body(body)
        .cloned()
        .ok_or_else(|| CommandError::bad("scan", "names no body"))?;
    let mut made = Vec::with_capacity(pieces.len());
    for (k, piece) in pieces.iter().enumerate() {
        let new = ctx
            .document
            .create_mesh_body(format!("{} {}", source.name, k + 1), piece)
            .ok_or_else(|| CommandError::failed("a piece did not make a body"))?;
        ctx.document.set_body_placement(new, source.placement);
        ctx.document.set_body_display(new, source.display);
        ctx.document.set_body_shading(new, source.shading);
        ctx.document.set_body_material(new, source.material.clone());
        ctx.document.set_body_scan(new, source.scan);
        if source.component.is_some() {
            ctx.document
                .set_body_component(new, source.component)
                .map_err(|e| CommandError::failed(e.to_string()))?;
        }
        made.push(new);
    }
    ctx.document.set_body_visible(body, false);
    Ok(made)
}

/// What `mesh.split` answers: the new bodies, by id.
pub(crate) fn answer(made: &[BodyId]) -> Value {
    json!({"bodies": made.iter().map(|b| b.0.to_string()).collect::<Vec<_>>()})
}
