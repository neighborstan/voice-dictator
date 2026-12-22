use crate::state::AppState;
use std::sync::LazyLock;
use tauri::image::Image;

const SIZE: u32 = 32;
static READY: LazyLock<Vec<u8>> = LazyLock::new(|| rhythm([69, 218, 156]));
static RECORDING: LazyLock<Vec<u8>> = LazyLock::new(|| rhythm([255, 89, 82]));
static BUSY: LazyLock<Vec<u8>> = LazyLock::new(|| rhythm([93, 171, 255]));
static WARNING: LazyLock<Vec<u8>> = LazyLock::new(|| rhythm([255, 186, 65]));

pub(super) fn for_state(state: AppState) -> Image<'static> {
    let rgba: &[u8] = match state {
        AppState::Idle => &READY,
        AppState::Recording => &RECORDING,
        AppState::Transcribing | AppState::Enhancing | AppState::Pasting => &BUSY,
        AppState::Error => &WARNING,
    };
    Image::new(rgba, SIZE, SIZE)
}

// Упрощённый «Ритм» для размеров системного трея. Тонкий графитовый контур
// отделяет белые полосы и точку состояния от светлой панели задач.
fn rhythm(dot: [u8; 3]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let half_heights = [5, 10, 14, 9, 5];
    for y in 0i32..32 {
        for x in 0i32..32 {
            let radius = (x - 25).pow(2) + (y - 25).pow(2);
            let mut color = [0, 0, 0, 0];
            for (index, h) in half_heights.iter().enumerate() {
                let left = index as i32 * 6 + 2;
                if (left - 1..=left + 4).contains(&x) && (y - 15).abs() <= *h + 1 {
                    color = [30, 47, 67, 220];
                }
                if (left..left + 4).contains(&x) && (y - 15).abs() <= *h {
                    color = [248, 251, 255, 255];
                }
            }
            if radius <= 42 {
                color = [30, 47, 67, 255];
            }
            if radius <= 26 {
                color = [dot[0], dot[1], dot[2], 255];
            }
            rgba.extend_from_slice(&color);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rhythm_keeps_the_shape_and_distinguishes_all_four_statuses() {
        let states = [
            AppState::Idle,
            AppState::Recording,
            AppState::Transcribing,
            AppState::Error,
        ];
        for (i, &state) in states.iter().enumerate() {
            let icon = for_state(state);
            assert_eq!(icon.rgba().len(), 32 * 32 * 4);
            assert_eq!(icon.rgba()[3], 0);
            assert_eq!(icon.rgba()[(15 * 32 + 15) * 4 + 3], 255);
            for &previous in &states[..i] {
                assert_ne!(for_state(previous).rgba(), icon.rgba());
            }
        }
        assert_eq!(
            for_state(AppState::Enhancing).rgba(),
            for_state(AppState::Pasting).rgba()
        );
        assert_eq!(
            for_state(AppState::Transcribing).rgba(),
            for_state(AppState::Pasting).rgba()
        );
    }
}
