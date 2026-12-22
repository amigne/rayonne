use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Nombre d'échecs tolérés par clé sur la fenêtre.
const MAX_ATTEMPTS: u32 = 5;
/// Durée de la fenêtre glissante.
const WINDOW: Duration = Duration::from_secs(15 * 60);

struct Attempt {
    count: u32,
    first: Instant,
}

/// Limiteur de tentatives en mémoire, par clé (p. ex. l'e-mail de connexion).
#[derive(Default)]
pub struct RateLimiter {
    inner: Mutex<HashMap<String, Attempt>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Indique si une nouvelle tentative est autorisée pour cette clé.
    pub fn check(&self, key: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        match map.get(key) {
            Some(a) if a.first.elapsed() >= WINDOW => {
                map.remove(key);
                true
            }
            Some(a) => a.count < MAX_ATTEMPTS,
            None => true,
        }
    }

    /// Enregistre un échec pour cette clé.
    pub fn record_failure(&self, key: &str) {
        let mut map = self.inner.lock().unwrap();
        let entry = map.entry(key.to_string()).or_insert(Attempt {
            count: 0,
            first: Instant::now(),
        });
        if entry.first.elapsed() >= WINDOW {
            entry.count = 0;
            entry.first = Instant::now();
        }
        entry.count += 1;
    }

    /// Réinitialise le compteur (après une connexion réussie).
    pub fn reset(&self, key: &str) {
        self.inner.lock().unwrap().remove(key);
    }
}
