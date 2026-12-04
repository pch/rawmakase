//! Stack-local History step name collector passed to slider and control
//! widgets during a single panel draw, then handed to `Editor::commit_pointer_draft`.
use crate::edit_session::history::Step;

#[derive(Debug, Default)]
pub struct StepName(Option<Step>);
impl StepName {
    /// Names the step being made `name`, showing `value`, replacing any name
    /// given earlier in this local draw pass.
    pub fn name(&mut self, name: String, value: String) {
        self.0 = Some(Step::new(name, value));
    }
    /// Takes the collected step name, leaving none.
    pub fn take(&mut self) -> Option<Step> {
        self.0.take()
    }
    /// The collected step name and value, for tests inspecting panel output.
    #[cfg(any(test, feature = "test-support"))]
    pub fn given(&self) -> Option<(String, String)> {
        self.0.as_ref().map(|s| (s.name.clone(), s.value.clone()))
    }
}
