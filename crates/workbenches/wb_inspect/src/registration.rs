//! The bench's tools: their ids, their registration and when each is
//! enabled.

use crate::{
    BEST_FIT, CLEARANCE, COMPARE_TOOL, ELEMENT_MAP, EXTRACT, InspectionWorkbench, OVERHANG, PIN,
    RESET_ALIGNMENT, SAVE_IGES, SAVE_REPORT, SAVE_STEP, SECTION, SHADOW, THICKNESS, TOLERANCE,
    align_commands, commands, construction, construction::Construction, construction::Made,
    dimension::DimKind, element, element::Element, making::characteristic_for, making::element_at,
    making::element_solid, making::selected_elements, mapping::compare_pair,
    mapping::thickness_body,
};
use core_document::workbench::ToolState;
use core_document::{BodyId, ToolDescriptor, WorkbenchContext, WorkbenchRuntimeContext};
use kernel_api::FitKind;

pub(crate) fn tool_id(kind: FitKind) -> String {
    format!("inspect.fit_{}", element::kind_word(kind).to_lowercase())
}

pub(crate) fn kind_of_tool(id: &str) -> Option<FitKind> {
    FitKind::ALL.into_iter().find(|k| tool_id(*k) == id)
}

fn dim_tool_id(kind: DimKind) -> String {
    format!("inspect.{}", kind.word().to_lowercase())
}

pub(crate) fn dim_kind_of_tool(id: &str) -> Option<DimKind> {
    DimKind::ALL.into_iter().find(|k| dim_tool_id(*k) == id)
}

fn construct_tool_id(made: Made) -> String {
    format!("inspect.construct_{}", made.word().to_lowercase())
}

pub(crate) fn made_of_tool(id: &str) -> Option<Made> {
    Made::ALL.into_iter().find(|m| construct_tool_id(*m) == id)
}

impl InspectionWorkbench {
    pub(super) fn register_tools(&self, context: &mut WorkbenchContext) {
        align_commands::configure(context);
        for kind in FitKind::ALL {
            context.register_tool(
                ToolDescriptor::new_action(
                    tool_id(kind),
                    format!("Fit {}", element::kind_word(kind).to_lowercase()),
                    Some("fit"),
                )
                .icon(element::icon(kind)),
            );
        }
        context.register_tool(
            ToolDescriptor::new_action(BEST_FIT, "Best fit to reference", Some("align"))
                .icon("joint-align"),
        );
        context.register_tool(
            ToolDescriptor::new_action(RESET_ALIGNMENT, "Reset alignment", Some("align"))
                .icon("home"),
        );
        context.register_tool(
            ToolDescriptor::new_action(SECTION, "Section", Some("section")).icon("clipping-plane"),
        );
        context.register_tool(
            ToolDescriptor::new_action(SHADOW, "Shadow outline", Some("section")).icon("cut"),
        );
        context.register_tool(
            ToolDescriptor::new_action(PIN, "Pin reading", Some("compare")).icon("datum-point"),
        );
        context.register_tool(
            ToolDescriptor::new_action(ELEMENT_MAP, "Map against element", Some("compare"))
                .icon("constraint-distance"),
        );
        context.register_tool(
            ToolDescriptor::new_action(SAVE_REPORT, "Save report…", Some("report")).icon("save"),
        );
        context.register_tool(
            ToolDescriptor::new_action(SAVE_STEP, "Save elements as STEP…", Some("report"))
                .icon("save"),
        );
        context.register_tool(
            ToolDescriptor::new_action(SAVE_IGES, "Save elements as IGES…", Some("report"))
                .icon("save"),
        );
        context.register_tool(
            ToolDescriptor::new_action(TOLERANCE, "Tolerance", Some("dimension"))
                .icon("constraint-perpendicular"),
        );
        context.register_tool(
            ToolDescriptor::new_action(
                THICKNESS,
                "Wall thickness",
                Some(core_document::INSPECT_CATEGORY),
            )
            .icon("thickness"),
        );
        context.register_tool(
            ToolDescriptor::new_action(
                EXTRACT,
                "Element as body",
                Some(core_document::INSPECT_CATEGORY),
            )
            .icon("body"),
        );
        context.register_tool(
            ToolDescriptor::new_action(
                CLEARANCE,
                "Fit check",
                Some(core_document::INSPECT_CATEGORY),
            )
            .icon("thickness"),
        );
        context.register_tool(
            ToolDescriptor::new_action(
                OVERHANG,
                "Overhangs",
                Some(core_document::INSPECT_CATEGORY),
            )
            .icon("thickness"),
        );
        context.register_tool(
            ToolDescriptor::new_action(COMPARE_TOOL, "Compare with reference", Some("compare"))
                .icon("measure"),
        );
        for made in Made::ALL {
            context.register_tool(
                ToolDescriptor::new_action(
                    construct_tool_id(made),
                    format!("Construct {}", made.word().to_lowercase()),
                    Some("construct"),
                )
                .icon(made.icon()),
            );
        }
        for kind in DimKind::ALL {
            context.register_tool(
                ToolDescriptor::new_action(dim_tool_id(kind), kind.word(), Some("dimension"))
                    .icon(kind.icon()),
            );
        }
        commands::configure(context);
    }

    pub(super) fn selection_state(
        &self,
        tool_id: &str,
        ctx: &WorkbenchRuntimeContext,
    ) -> ToolState<'static> {
        let bodies = ctx.document.bodies();
        let has_scan = || {
            bodies
                .iter()
                .any(|b| ctx.document.body_scan(b.id).is_some())
        };
        let need_scan = ToolState::blocked("Import a scan first.");
        if tool_id == align_commands::POINTS {
            return if !has_scan() {
                need_scan
            } else if bodies.len() < 2 {
                ToolState::blocked("Scan present. Add a second body for the reference points.")
            } else {
                ToolState::ready(0)
            };
        }
        if align_commands::owns(tool_id) {
            return if align_commands::selected_args(tool_id, ctx).is_some() {
                ToolState::ready(if tool_id == align_commands::DATUMS {
                    95
                } else {
                    0
                })
            } else if tool_id == align_commands::DATUMS {
                ToolState::blocked(
                    "On one scan, select two nonparallel planes or axes, then a point, sphere, circle or plane for zero.",
                )
            } else if ctx.kernel.is_none() {
                ToolState::blocked("Open the scan with the geometry kernel available.")
            } else {
                ToolState::blocked("Select one scan with mesh geometry or import a scan.")
            };
        }
        if let Some(kind) = dim_kind_of_tool(tool_id) {
            let count = selected_elements(ctx).len();
            return if count == kind.operands() {
                ToolState::ready(0)
            } else if kind == DimKind::Diameter {
                ToolState::blocked("Select one round element to measure its diameter.")
            } else if count == 1 {
                ToolState::blocked("One element selected. Ctrl-click a second on the same scan.")
            } else {
                ToolState::blocked("Select exactly two elements on the same scan.")
            };
        }
        match tool_id {
            // While a fit runs, a click stops it.
            BEST_FIT if self.tab.fitting.running() => ToolState::ready(0),
            COMPARE_TOOL | CLEARANCE | BEST_FIT => match compare_pair(ctx) {
                Some((scan, reference)) => {
                    let selected = ctx.selected_body_id.map(BodyId);
                    ToolState::ready(if selected == Some(scan) || selected == Some(reference) {
                        85
                    } else {
                        0
                    })
                }
                None => ToolState::blocked(
                    "Use one scan and one non-scan reference with geometry. Select the one to use if several match.",
                ),
            },
            PIN => {
                if bodies
                    .iter()
                    .any(|b| self.shown_map(ctx.document, b.id).is_some())
                {
                    ToolState::ready(0)
                } else {
                    ToolState::blocked("Show a map on a body before pinning a reading.")
                }
            }
            ELEMENT_MAP | EXTRACT => match selected_elements(ctx).as_slice() {
                [_] if tool_id == ELEMENT_MAP => ToolState::ready(85),
                [one] if element_solid(ctx.document, *one, 2.0).is_ok() => ToolState::ready(70),
                [_] => ToolState::blocked(
                    "Select a bounded surface element, such as a fitted cylinder.",
                ),
                _ => ToolState::blocked("Select exactly one inspection element in the tree."),
            },
            SHADOW | SECTION => match selected_elements(ctx).as_slice() {
                [one]
                    if element_at(ctx.document, *one).is_some_and(|e| {
                        !matches!(e.result.shape, kernel_api::FittedShape::Sphere { .. })
                    }) =>
                {
                    ToolState::ready(80)
                }
                [] if ctx
                    .selected_body_id
                    .is_some_and(|b| ctx.document.body_scan(BodyId(b)).is_some()) =>
                {
                    ToolState::ready(80)
                }
                _ => ToolState::blocked(
                    "Select a scan or one element with a direction, such as a plane.",
                ),
            },
            SAVE_STEP | SAVE_IGES => {
                if self.construction_items(ctx.document, None).is_empty() {
                    ToolState::blocked("Fit an element or create a section or outline to export.")
                } else {
                    ToolState::ready(0)
                }
            }
            SAVE_REPORT => {
                if ctx
                    .document
                    .feature_tree()
                    .all_nodes()
                    .any(|(_, n)| n.workbench_id.as_str() == element::KIND)
                {
                    ToolState::ready(0)
                } else {
                    ToolState::blocked("Fit an element on the scan for the report.")
                }
            }
            THICKNESS | OVERHANG => match thickness_body(ctx) {
                Some(_) => ToolState::ready(75),
                None => ToolState::blocked("Select a body with solid or mesh geometry."),
            },
            RESET_ALIGNMENT => {
                let scan = compare_pair(ctx)
                    .map(|(scan, _)| scan)
                    .or_else(|| ctx.selected_body_id.map(BodyId))
                    .filter(|b| ctx.document.body_scan(*b).is_some());
                match scan {
                    Some(b) if !ctx.document.body_placement(b).is_identity() => ToolState::ready(0),
                    Some(_) => ToolState::blocked(
                        "This scan is already at its starting placement. Select a moved scan.",
                    ),
                    None => ToolState::blocked("Select a scan that has been moved or aligned."),
                }
            }
            TOLERANCE => {
                if characteristic_for(&picked_elements(ctx)).is_some() {
                    ToolState::ready(90)
                } else {
                    ToolState::blocked(
                        "Select one fitted element for form, or two planes or axes for orientation.",
                    )
                }
            }
            _ => {
                if let Some(made) = made_of_tool(tool_id) {
                    let trial = Construction {
                        name: String::new(),
                        scan: BodyId(uuid::Uuid::nil()),
                        made,
                        from: Vec::new(),
                        offset: 0.0,
                    };
                    return if construction::build(&trial, &picked_elements(ctx)).is_ok() {
                        ToolState::ready(90)
                    } else {
                        ToolState::blocked(made.takes())
                    };
                }
                if kind_of_tool(tool_id).is_some() && ctx.current_marking().is_none() && !has_scan()
                {
                    return need_scan;
                }
                ToolState::ready(0)
            }
        }
    }
}

fn picked_elements(ctx: &WorkbenchRuntimeContext) -> Vec<Element> {
    selected_elements(ctx)
        .into_iter()
        .filter_map(|id| element_at(ctx.document, id))
        .collect()
}
