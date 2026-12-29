//! Guild-scoped, immutable emoji images. Only membership grants file access.
use crate::{
    AppState,
    auth::AuthUser,
    db,
    error::{ApiError, ApiResult},
    storage,
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use image::{AnimationDecoder, ImageFormat};
use sivryn_protocol::{
    FileId, GuildId,
    api::GuildEmoji,
    gateway::{Audience, Event},
    permissions::Permissions,
};
use std::io::Cursor;
use uuid::Uuid;

pub(super) async fn list(state: &AppState, guild: GuildId) -> ApiResult<Vec<GuildEmoji>> {
    let rows: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT name,file_id FROM guild_emojis WHERE guild_id=$1 ORDER BY name")
            .bind(guild.0)
            .fetch_all(&state.db)
            .await?;
    Ok(rows.into_iter().map(|(name, id)| GuildEmoji { name, file_id: FileId(id) }).collect())
}

fn validate(bytes: &[u8]) -> Option<&'static str> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format()?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Gif) {
        return None;
    }
    let (w, h) = reader.into_dimensions().ok()?;
    if !(1..=128).contains(&w) || !(1..=128).contains(&h) {
        return None;
    }
    if format == ImageFormat::Gif {
        let d = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
        let mut frames = d.into_frames();
        frames.next()?.ok()?;
        for (i, f) in frames.enumerate() {
            if i >= 119 {
                return None;
            }
            f.ok()?;
        }
        Some("image/gif")
    } else {
        image::load_from_memory_with_format(bytes, format).ok()?;
        Some("image/png")
    }
}

pub async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((guild, name)): Path<(GuildId, String)>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<GuildEmoji>)> {
    db::require(&state.db, guild, auth.id, Permissions::MANAGE_GUILD).await?;
    if !GuildEmoji::valid_name(&name) {
        return Err(ApiError::BadRequest("invalid emoji name".into()));
    }
    let data = body.clone();
    let mime = tokio::task::spawn_blocking(move || validate(&data))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| ApiError::BadRequest("expected PNG or GIF up to 128x128 and 120 frames".into()))?;
    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT id FROM guilds WHERE id=$1 FOR UPDATE").bind(guild.0).execute(&mut *tx).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM guild_emojis WHERE guild_id=$1")
        .bind(guild.0)
        .fetch_one(&mut *tx)
        .await?;
    if count >= 100 {
        return Err(ApiError::BadRequest("at most 100 guild emojis".into()));
    }
    let id = FileId::new();
    sqlx::query("INSERT INTO files(id,uploader_id,guild_id,size,content_type) VALUES($1,$2,$3,$4,$5)")
        .bind(id.0)
        .bind(auth.id.0)
        .bind(guild.0)
        .bind(body.len() as i64)
        .bind(mime)
        .execute(&mut *tx)
        .await?;
    let inserted =
        sqlx::query("INSERT INTO guild_emojis(guild_id,name,file_id) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(guild.0)
            .bind(&name)
            .bind(id.0)
            .execute(&mut *tx)
            .await?;
    if inserted.rows_affected() == 0 {
        return Err(ApiError::Conflict("emoji name already taken".into()));
    }
    storage::save(&state.config.files_dir, id, &body).await.map_err(anyhow::Error::from)?;
    if let Err(e) = tx.commit().await {
        storage::remove(&state.config.files_dir, id).await;
        return Err(e.into());
    }
    announce(&state, guild).await?;
    Ok((StatusCode::CREATED, Json(GuildEmoji { name, file_id: id })))
}

pub async fn remove(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((guild, id)): Path<(GuildId, FileId)>,
) -> ApiResult<StatusCode> {
    db::require(&state.db, guild, auth.id, Permissions::MANAGE_GUILD).await?;
    let result=sqlx::query("DELETE FROM files WHERE id=$1 AND guild_id=$2 AND EXISTS(SELECT 1 FROM guild_emojis WHERE file_id=$1 AND guild_id=$2)")
        .bind(id.0).bind(guild.0).execute(&state.db).await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    storage::remove(&state.config.files_dir, id).await;
    announce(&state, guild).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn announce(state: &AppState, id: GuildId) -> ApiResult<()> {
    let guild = db::guild(&state.db, id).await?;
    state.events.publish(Audience::Guild(id), Event::GuildUpdate { guild });
    Ok(())
}
