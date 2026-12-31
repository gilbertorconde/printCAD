//! The bench's tools: their registration and when each is enabled.

use crate::joint::Anchor;
use crate::{AssemblyWorkbench, Gearing, JointKind, JointTool, commands, handles, joints};
use core_document::workbench::ToolState;
use core_document::{ToolDescriptor, WorkbenchContext, WorkbenchRuntimeContext};

impl AssemblyWorkbench {
    pub(crate) fn register_tools(&self, context: &mut WorkbenchContext) {
        commands::register(context);
        let tool = |id: &str, label: &str, icon: &'static str| {
            let category = match id {
                "asm.couple" | "asm.motion" => "motion",
                "asm.parts" => "parts",
                _ if JointTool::ALL.iter().any(|j| j.command() == id) => "joints",
                _ => "arrange",
            };
            ToolDescriptor::new_action(id, label, Some(category))
                .icon(icon)
                .row(1)
        };
        let check = |id: &str, label: &str, icon: &'static str| {
            ToolDescriptor::new_action(id, label, Some(core_document::INSPECT_CATEGORY))
                .icon(icon)
                .row(1)
        };
        for joint in JointTool::ALL {
            context.register_tool(
                tool(joint.command(), joint.label(), joint.icon()).shortcut(joint.shortcut()),
            );
        }
        context.register_tool(tool("asm.couple", "Couple joints", "involute-gear").shortcut("K"));
        context.register_tool(
            tool("asm.motion", "Motion over time", "polar-pattern").shortcut("Shift+M"),
        );
        context.register_tool(tool("asm.move", "Move body", "move-geometry").shortcut("G"));
        context.register_action(
            core_document::ActionDescriptor::new(
                handles::MODE_ACTION,
                "Move body: switch the handles between moving and turning",
            )
            .category("arrange")
            .shortcut("Shift+G"),
        );
        context.register_tool(tool("asm.explode", "Exploded view", "scale-geometry").shortcut("E"));
        context.register_tool(
            tool("asm.collisions", "Stop drags at collisions", "boolean").shortcut("C"),
        );
        context.register_tool(tool("asm.group", "Rigid group", "tree-group").shortcut("U"));
        context.register_tool(tool("asm.copy", "Insert linked copies", "clone").shortcut("Y"));
        context
            .register_tool(tool("asm.replace", "Replace body", "carbon-copy").shortcut("Shift+Y"));
        context.register_tool(tool("asm.ground", "Ground body", "constraint-lock").shortcut("F"));
        context.register_tool(tool("asm.solve", "Solve joints", "refresh").shortcut("S"));
        context.register_tool(
            tool("asm.save_state", "Save assembly state", "save").shortcut("Shift+E"),
        );
        context.register_tool(tool("asm.parts", "Parts list", "file-document").shortcut("B"));
        // The checks, which Inspect lists too.
        context.register_tool(
            check("asm.interference", "Check interference", "check-geometry").shortcut("I"),
        );
        context
            .register_tool(check("asm.mass", "Mass and centre of mass", "measure").shortcut("W"));
    }

    pub(crate) fn selection_state(
        &self,
        tool_id: &str,
        ctx: &WorkbenchRuntimeContext,
    ) -> ToolState<'static> {
        let count = ctx.document.bodies().len();
        let pair = ToolState::blocked(if count == 0 {
            "Create or import two bodies."
        } else {
            "One body present. Insert a linked copy or add another body."
        });
        if let Some(joint) = JointTool::of_command(tool_id) {
            if count < 2 {
                return pair;
            }
            let face = ctx.selected_face.as_ref();
            return ToolState::ready(match joint {
                JointTool::Mate if face.and_then(Anchor::plane_of).is_some() => 100,
                JointTool::Align | JointTool::Hinge if face.and_then(Anchor::axis_of).is_some() => {
                    95
                }
                JointTool::Align | JointTool::Hinge if face.is_none() => {
                    match ctx.selected_edges.last() {
                        Some(edge) if edge.circle.is_some() => 100,
                        Some(_) => 80,
                        None => 0,
                    }
                }
                _ => 0,
            });
        }
        match tool_id {
            "asm.interference" | "asm.explode" | "asm.group" | "asm.replace" if count < 2 => pair,
            "asm.parts" | "asm.mass" | "asm.save_state" if count == 0 => {
                ToolState::blocked("Create or import a body first.")
            }
            "asm.copy" | "asm.replace" | "asm.move" | "asm.ground" => {
                if Self::body_to_move(ctx).is_none() {
                    return ToolState::blocked("Select a body or one of its features.");
                }
                ToolState::ready(match tool_id {
                    "asm.move" => 85,
                    "asm.copy" => 70,
                    _ => 0,
                })
            }
            "asm.motion"
                if !joints(ctx.document).iter().any(|j| {
                    matches!(
                        j.feature.kind,
                        JointKind::Hinge { .. } | JointKind::Slider { .. }
                    )
                }) =>
            {
                ToolState::blocked("Add a hinge or slider to drive.")
            }
            "asm.solve" if joints(ctx.document).is_empty() => {
                ToolState::blocked("Create a joint first.")
            }
            "asm.couple" => {
                let all = joints(ctx.document);
                if all.iter().any(|a| {
                    all.iter().any(|b| {
                        a.id != b.id && Gearing::suiting(&a.feature.kind, &b.feature.kind).is_some()
                    })
                }) {
                    ToolState::ready(0)
                } else {
                    ToolState::blocked("Create two hinges, or a hinge and a slider.")
                }
            }
            "asm.interference" | "asm.explode" | "asm.group" | "asm.parts" | "asm.mass"
            | "asm.save_state" | "asm.motion" | "asm.solve" | "asm.collisions" => {
                ToolState::ready(0)
            }
            _ => ToolState::blocked("Choose an Assembly tool."),
        }
    }
}
