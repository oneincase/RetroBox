use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemInfo {
    pub id: String,
    pub display_name: String,
    pub platform: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameResult {
    pub frame_number: u64,
    pub audio_samples: usize,
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum CoreError {
    GameNotLoaded,
    InvalidState,
    Unsupported(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GameNotLoaded => write!(f, "game is not loaded"),
            Self::InvalidState => write!(f, "invalid save state"),
            Self::Unsupported(value) => write!(f, "unsupported operation: {value}"),
        }
    }
}

impl std::error::Error for CoreError {}

#[allow(dead_code)]
pub trait EmulatorCore: Send {
    fn system_info(&self) -> SystemInfo;
    fn load_game(&mut self, game: &[u8]) -> Result<(), CoreError>;
    fn run_frame(&mut self, input: u32) -> Result<FrameResult, CoreError>;
    fn serialize_state(&self) -> Result<Vec<u8>, CoreError>;
    fn deserialize_state(&mut self, state: &[u8]) -> Result<(), CoreError>;
    fn reset(&mut self);
}

#[derive(Default)]
pub struct DemoCore {
    loaded: bool,
    frame_number: u64,
    game_hash: u64,
}

impl EmulatorCore for DemoCore {
    fn system_info(&self) -> SystemInfo {
        SystemInfo {
            id: "demo-snes".into(),
            display_name: "Demo SNES Core".into(),
            platform: "snes".into(),
        }
    }

    fn load_game(&mut self, game: &[u8]) -> Result<(), CoreError> {
        if game.is_empty() {
            return Err(CoreError::GameNotLoaded);
        }
        self.game_hash = game.iter().fold(0u64, |hash, byte| {
            hash.wrapping_mul(16777619).wrapping_add(u64::from(*byte))
        });
        self.frame_number = 0;
        self.loaded = true;
        Ok(())
    }

    fn run_frame(&mut self, _input: u32) -> Result<FrameResult, CoreError> {
        if !self.loaded {
            return Err(CoreError::GameNotLoaded);
        }
        self.frame_number += 1;
        Ok(FrameResult {
            frame_number: self.frame_number,
            audio_samples: 735,
        })
    }

    fn serialize_state(&self) -> Result<Vec<u8>, CoreError> {
        if !self.loaded {
            return Err(CoreError::GameNotLoaded);
        }
        let mut bytes = Vec::with_capacity(16);
        bytes.extend_from_slice(&self.game_hash.to_le_bytes());
        bytes.extend_from_slice(&self.frame_number.to_le_bytes());
        Ok(bytes)
    }

    fn deserialize_state(&mut self, state: &[u8]) -> Result<(), CoreError> {
        if state.len() != 16 {
            return Err(CoreError::InvalidState);
        }
        self.game_hash = u64::from_le_bytes(
            state[0..8]
                .try_into()
                .map_err(|_| CoreError::InvalidState)?,
        );
        self.frame_number = u64::from_le_bytes(
            state[8..16]
                .try_into()
                .map_err(|_| CoreError::InvalidState)?,
        );
        self.loaded = true;
        Ok(())
    }

    fn reset(&mut self) {
        self.loaded = false;
        self.frame_number = 0;
        self.game_hash = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_core_round_trips_a_save_state() {
        let mut core = DemoCore::default();
        core.load_game(b"legal-test-rom").unwrap();
        core.run_frame(0).unwrap();
        core.run_frame(0).unwrap();
        let state = core.serialize_state().unwrap();
        let mut restored = DemoCore::default();
        restored.deserialize_state(&state).unwrap();
        assert_eq!(restored.run_frame(0).unwrap().frame_number, 3);
    }
}
