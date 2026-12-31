use core_document::ToolDescriptor;

/// Eligible tool indices, most relevant first with ties in registration order.
pub fn context_tools(
    tools: &[ToolDescriptor],
    states: &[core_document::workbench::ToolState<'_>],
    settings: &settings::UserSettings,
) -> Vec<usize> {
    let mut ranked: Vec<_> = tools
        .iter()
        .zip(states)
        .enumerate()
        .filter_map(|(index, (tool, state))| {
            (state.reason.is_none()
                && state.relevance > 0
                && tool.planned.is_none()
                && !settings.hidden_actions.contains(&tool.id))
            .then_some(index)
        })
        .collect();
    ranked.sort_unstable_by_key(|&i| (std::cmp::Reverse(states[i].relevance), i));
    ranked
}

#[cfg(test)]
mod context_tests {
    use super::*;
    use core_document::workbench::ToolState;

    #[test]
    fn recommendations_skip_unavailable_and_hidden_choices_without_losing_overflow() {
        let mut settings = settings::UserSettings::default();
        settings.hidden_actions.push("hidden".into());
        let mut tools: Vec<_> = [
            "ordinary", "hidden", "blocked", "planned", "last", "first", "a", "b", "c",
        ]
        .into_iter()
        .map(|id| ToolDescriptor::new_action(id, id, None::<String>))
        .collect();
        tools[3] = tools[3].clone().planned("In development");
        let states = [
            ToolState::ready(0),
            ToolState::ready(100),
            ToolState::blocked("Pick a body"),
            ToolState::ready(99),
            ToolState::ready(1),
            ToolState::ready(50),
            ToolState::ready(20),
            ToolState::ready(20),
            ToolState::ready(20),
        ];
        let names: Vec<_> = context_tools(&tools, &states, &settings)
            .into_iter()
            .map(|i| tools[i].id.as_str())
            .collect();
        assert_eq!(names, ["first", "a", "b", "c", "last"]);
    }
}
