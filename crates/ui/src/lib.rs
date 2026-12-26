pub mod anim;
pub mod auth_field;
#[cfg(test)]
pub mod design_lint;
pub mod effect_shape;
pub mod glass;
// Public, and not test-only, so other crates' widget tests can share the one
// GTK thread too: a cfg(test) module is invisible outside this crate's tests.
pub mod glass_fade;
#[doc(hidden)]
pub mod gtk_test;
pub mod preset;
pub mod scatter;
pub mod shell;
pub mod teardown;
pub mod theme;
pub mod ui;
pub mod window_view;
