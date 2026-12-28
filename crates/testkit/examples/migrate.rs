use std::path::Path;

use sqlx::PgPool;
use sqlx::migrate::Migrator;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    Migrator::new(Path::new("migrations"))
        .await?
        .run(&db)
        .await?;
    Ok(())
}
