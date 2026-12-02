//! Schema for `SoundParams` (hand-maintained). `src/sound_params.rs` only holds the
//! `sound_params! { ... }` invocation with the values, so tools/sound_lab can regenerate it.
//!
//! Each entry: `field: default, min, max, "label";` inside a `group { ... }` block.
//! The macro generates:
//! - `SoundParams` (all `f32`) and `DEFAULT_PARAMS`
//! - `PARAM_INFO` (name / label / group / range per field, in declaration order)
//! - `SoundParams::get(i)` / `set(i, v)` by index (for generic sliders / presets / tests)

macro_rules! sound_params {
    ($( $group:ident { $( $field:ident : $default:expr, $min:expr, $max:expr, $label:expr ; )* } )*) => {
        /// All tunable sound parameters (see tools/sound_lab).
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct SoundParams {
            $($( pub $field: f32, )*)*
        }

        /// Parameters the game ships with.
        pub const DEFAULT_PARAMS: SoundParams = SoundParams {
            $($( $field: $default, )*)*
        };

        /// Slider metadata for one parameter.
        #[allow(dead_code)] // used by tools/sound_lab and tests
        #[derive(Clone, Copy, Debug)]
        pub struct ParamInfo {
            pub name: &'static str,
            pub label: &'static str,
            pub group: &'static str,
            pub min: f32,
            pub max: f32,
        }

        #[allow(dead_code)] // used by tools/sound_lab and tests
        pub const PARAM_INFO: &[ParamInfo] = &[
            $($( ParamInfo {
                name: stringify!($field),
                label: $label,
                group: stringify!($group),
                min: $min,
                max: $max,
            }, )*)*
        ];

        #[allow(dead_code)] // used by tools/sound_lab and tests
        impl SoundParams {
            pub fn get(&self, index: usize) -> f32 {
                let values = [$($( self.$field, )*)*];
                values[index]
            }

            pub fn set(&mut self, index: usize, value: f32) {
                let mut i = 0usize;
                $($(
                    if i == index {
                        self.$field = value;
                    }
                    i += 1;
                )*)*
                let _ = i;
            }
        }
    };
}
