//! Motor liviano de movimiento: resortes 1D con rebote orgánico y clamp de `dt`.
//! Inspirado en el crate `motion` de fursonek/smooth (omega/zeta, interrumpible en cualquier momento).
//! Si «Reducir animaciones» (o Windows sin efectos) está activo, todo resuelve al instante.

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;

static REDUCED: AtomicBool = AtomicBool::new(false);

/// Preferencia efectiva de movimiento reducido (la fija `appearance` sumando Windows + Ajustes).
pub fn reduced() -> bool {
    REDUCED.load(Ordering::Relaxed)
}

pub fn set_reduced(on: bool) {
    REDUCED.store(on, Ordering::Relaxed);
}

/// Presets de resortes calibrados para la UI (mass = 1). Subamortiguados a propósito:
/// todos tienen overshoot visible y vuelven a asentarse rápido.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpringPreset {
    /// Pill de segmented controls / indicador de navegación: rebote elástico visible.
    Pill,
    /// Thumb de toggle: elástico y rápido, con bounce al llegar.
    Toggle,
    /// Hover/press de botones y cards: chico pero claramente saltarín.
    Hover,
    /// Transición entre vistas/páginas: slide con un rebote suave al asentarse.
    View,
    /// Aparición/elevación de tarjetas: overshoot marcado.
    Card,
    /// Rebote fuerte para micro-feedback (swatches, clicks).
    Bounce,
}

impl SpringPreset {
    /// (stiffness, damping) con damping = 2 * zeta * sqrt(stiffness).
    /// zeta < 1 = sistema subamortiguado (rebota antes de asentarse).
    pub const fn params(self) -> (f32, f32) {
        match self {
            SpringPreset::Pill => (320.0, 18.0),   // zeta ~0.50, overshoot ~16%
            SpringPreset::Toggle => (420.0, 19.0), // zeta ~0.46, overshoot ~19%
            SpringPreset::Hover => (520.0, 25.0),  // zeta ~0.55, overshoot ~13%
            SpringPreset::View => (260.0, 18.0),   // zeta ~0.56, overshoot ~12%
            SpringPreset::Card => (380.0, 16.0),   // zeta ~0.41, overshoot ~25%
            SpringPreset::Bounce => (420.0, 14.0), // zeta ~0.34, overshoot ~32%
        }
    }
}

/// Resorte 1D con estado explícito, interrumpible: cambiar `target` conserva `value` y `velocity`.
#[derive(Clone, Copy, Debug)]
pub struct SpringState {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl SpringState {
    /// Clamp máximo de `dt` para evitar saltos después de una pausa o un frame perdido.
    pub const MAX_DT: f32 = 0.05;
    const SUBSTEP: f32 = 1.0 / 240.0;
    const EPS_VALUE: f32 = 0.0004;
    const EPS_VEL: f32 = 0.004;

    pub fn new(value: f32, stiffness: f32, damping: f32) -> Self {
        Self { value, velocity: 0.0, target: value, stiffness, damping }
    }

    pub fn with_preset(value: f32, preset: SpringPreset) -> Self {
        let (k, d) = preset.params();
        Self::new(value, k, d)
    }

    /// Apunta a un nuevo objetivo conservando posición y velocidad (no salta al interrumpir).
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Fija valor y objetivo al instante (sin animación).
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// Avanza `dt` segundos con integración semi-implícita y subpasos estables.
    /// Devuelve el valor actual. Con movimiento reducido resuelve instantáneamente.
    pub fn update(&mut self, dt: f32) -> f32 {
        if reduced() {
            self.value = self.target;
            self.velocity = 0.0;
            return self.value;
        }
        if !dt.is_finite() || dt <= 0.0 {
            return self.value;
        }
        let dt = dt.min(Self::MAX_DT);
        let steps = (dt / Self::SUBSTEP).ceil().max(1.0) as usize;
        let h = dt / steps as f32;
        for _ in 0..steps {
            let accel = (self.target - self.value) * self.stiffness - self.velocity * self.damping;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
        if (self.value - self.target).abs() < Self::EPS_VALUE && self.velocity.abs() < Self::EPS_VEL {
            self.value = self.target;
            self.velocity = 0.0;
        }
        self.value
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < Self::EPS_VALUE && self.velocity.abs() < Self::EPS_VEL
    }
}

/// Anima un valor persistido en la memoria temporal de `egui` (por `id`).
/// Cada frame: fija el objetivo, avanza con `dt` (normalmente `ctx.input(|i| i.stable_dt)`)
/// y pide repintado mientras no haya asentado.
pub fn animate_spring(ctx: &egui::Context, id: egui::Id, target: f32, dt: f32, preset: SpringPreset) -> f32 {
    let (k, d) = preset.params();
    let (value, settled) = ctx.data_mut(|data| {
        let mut state = data
            .get_temp::<SpringState>(id)
            .unwrap_or_else(|| SpringState::new(target, k, d));
        state.stiffness = k;
        state.damping = d;
        state.set_target(target);
        let value = state.update(dt);
        let settled = state.is_settled();
        data.insert_temp(id, state);
        (value, settled)
    });
    if !settled {
        ctx.request_repaint();
    }
    value
}

/// `dt` estable del frame actual, ya saneado.
pub fn frame_dt(ctx: &egui::Context) -> f32 {
    let dt = ctx.input(|i| i.stable_dt);
    if dt.is_finite() { dt.clamp(0.0, SpringState::MAX_DT) } else { 0.0 }
}

pub fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    fn guard() -> std::sync::MutexGuard<'static, ()> {
        let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_reduced(false);
        g
    }

    #[test]
    fn spring_converges_to_target() {
        let _g = guard();
        let mut s = SpringState::with_preset(0.0, SpringPreset::Pill);
        s.set_target(1.0);
        for _ in 0..300 {
            s.update(1.0 / 60.0);
        }
        assert!((s.value - 1.0).abs() < 1e-3, "value {}", s.value);
        assert!(s.velocity.abs() < 1e-2);
        assert!(s.is_settled());
    }

    #[test]
    fn all_presets_overshoot_and_settle() {
        let _g = guard();
        for preset in [
            SpringPreset::Pill,
            SpringPreset::Toggle,
            SpringPreset::Hover,
            SpringPreset::View,
            SpringPreset::Card,
            SpringPreset::Bounce,
        ] {
            let mut s = SpringState::with_preset(0.0, preset);
            s.set_target(1.0);
            let mut peak = 0.0f32;
            for _ in 0..1200 {
                peak = peak.max(s.update(1.0 / 120.0));
            }
            assert!(peak > 1.05, "{preset:?} debería rebotar visible: {peak}");
            assert!((s.value - 1.0).abs() < 1e-3, "{preset:?} no asentó: {}", s.value);
            assert!(s.velocity.abs() < 1e-2, "{preset:?} conserva velocidad: {}", s.velocity);
        }
    }

    #[test]
    fn bounce_preset_overshoots_and_settles() {
        let _g = guard();
        let mut s = SpringState::with_preset(0.0, SpringPreset::Bounce);
        s.set_target(1.0);
        let mut peak = 0.0f32;
        for _ in 0..360 {
            peak = peak.max(s.update(1.0 / 120.0));
        }
        assert!(peak > 1.02, "debería rebotar por encima del objetivo: {peak}");
        assert!((s.value - 1.0).abs() < 1e-3);
    }

    #[test]
    fn dt_is_clamped_after_long_pause() {
        let _g = guard();
        let mut a = SpringState::with_preset(0.0, SpringPreset::Hover);
        let mut b = SpringState::with_preset(0.0, SpringPreset::Hover);
        a.set_target(100.0);
        b.set_target(100.0);
        a.update(10.0);
        b.update(SpringState::MAX_DT);
        assert_eq!(a.value, b.value);
        assert!(a.value.is_finite());
        assert!(a.value <= 100.0 + 1e-3);
        // dt inválido no rompe el estado.
        let before = a.value;
        assert_eq!(a.update(f32::NAN), before);
        assert_eq!(a.update(-1.0), before);
    }

    #[test]
    fn interrupting_keeps_position_and_velocity() {
        let _g = guard();
        let mut s = SpringState::with_preset(0.0, SpringPreset::Pill);
        s.set_target(100.0);
        for _ in 0..6 {
            s.update(1.0 / 60.0);
        }
        let (x, v) = (s.value, s.velocity);
        assert!(v > 0.0);
        s.set_target(-50.0);
        assert_eq!((s.value, s.velocity), (x, v));
    }

    #[test]
    fn reduced_motion_is_instant() {
        let _g = guard();
        set_reduced(true);
        let mut s = SpringState::with_preset(0.0, SpringPreset::Bounce);
        s.set_target(1.0);
        assert_eq!(s.update(1.0 / 60.0), 1.0);
        assert_eq!(s.velocity, 0.0);
        assert!(s.is_settled());
        set_reduced(false);
    }

    #[test]
    fn animate_spring_stores_state_in_egui_memory() {
        let _g = guard();
        let ctx = egui::Context::default();
        let id = egui::Id::new("test-spring");
        let start = animate_spring(&ctx, id, 0.0, 1.0 / 60.0, SpringPreset::Toggle);
        assert_eq!(start, 0.0, "el primer frame asienta en el objetivo inicial");
        let v0 = animate_spring(&ctx, id, 1.0, 1.0 / 60.0, SpringPreset::Toggle);
        assert!(v0 > 0.0 && v0 < 1.0, "arranca animando: {v0}");
        for _ in 0..240 {
            animate_spring(&ctx, id, 1.0, 1.0 / 60.0, SpringPreset::Toggle);
        }
        let v1 = animate_spring(&ctx, id, 1.0, 1.0 / 60.0, SpringPreset::Toggle);
        assert!((v1 - 1.0).abs() < 1e-3);
    }

    #[test]
    fn easings_are_bounded() {
        for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
            assert!((0.0..=1.0).contains(&smoothstep(t)));
        }
        assert_eq!(smoothstep(0.0), 0.0);
        assert_eq!(smoothstep(1.0), 1.0);
    }
}
