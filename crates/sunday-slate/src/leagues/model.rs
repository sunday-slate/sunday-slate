#[derive(Debug, Clone, sqlx::FromRow)]
pub struct League {
    pub id: i64,
    pub name: String,
}
