/// Configuration de l'application, lue depuis l'environnement.
#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            database_url: std::env::var("DATABASE_URL")
                .map_err(|_| anyhow::anyhow!("variable DATABASE_URL manquante"))?,
            bind_addr: std::env::var("RAYONNE_BIND")
                .unwrap_or_else(|_| "0.0.0.0:8080".to_string()),
        })
    }
}
