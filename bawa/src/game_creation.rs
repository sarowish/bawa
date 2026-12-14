use crate::app::StatefulList;
use bawa_core::Preset;

#[derive(Default)]
pub enum Step {
    #[default]
    EnterName,
    PresetOrManual(bool),
    Presets(StatefulList<&'static Preset>),
    SaveFileLocations(StatefulList<String>),
    EnterPath,
}

#[derive(Default)]
pub struct CreatingGame {
    pub name: Option<String>,
    pub edit: bool,
    pub step: Step,
}

impl CreatingGame {
    /// Starts editing the selected game's save-file path. Follow it with
    /// `App::choose_save_file_path`.
    pub fn edit_path() -> Self {
        Self {
            edit: true,
            ..Self::default()
        }
    }

    pub fn load_presets(&mut self) {
        self.step = Step::Presets(StatefulList::with_items(
            bawa_core::presets().iter().collect(),
        ));
    }
}
