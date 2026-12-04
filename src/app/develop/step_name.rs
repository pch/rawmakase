//! Stack-local History step name collector passed to slider and control
//! widgets during a single panel draw, then handed to `Editor::commit_pointer_draft`.
use crate::edit_session::history::Step;

#[derive(Debug, Default)]
pub(in crate::app) struct StepName(Option<Step>);
impl StepName {
    /// Names the step being made `name`, showing `value`, replacing any name
    /// given earlier in this local draw pass.
    pub(in crate::app) fn name(&mut self, name: String, value: String) {
        self.0 = Some(Step::new(name, value));
    }
    /// Takes the collected step name, leaving none.
    pub(in crate::app) fn take(&mut self) -> Option<Step> {
        self.0.take()
    }
    /// The collected step name and value, for tests inspecting panel output.
    #[cfg(test)]
    pub(in crate::app) fn given(&self) -> Option<(String, String)> {
        self.0.as_ref().map(|s| (s.name.clone(), s.value.clone()))
    }
}
