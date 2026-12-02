//! Thin gRPC handlers: read the caller from metadata, delegate to biz.

use std::sync::Arc;

use tonic::{Request, Response, Status};

use crate::manager::biz::NotesBiz;
use crate::manager::validate::user_id_from_metadata;
use crate::pb::service::notes as pb;
use crate::pb::service::notes::notes_service_server::NotesService;

pub struct NotesHandler {
    biz: Arc<NotesBiz>,
}

impl NotesHandler {
    pub fn new(biz: Arc<NotesBiz>) -> Self {
        Self { biz }
    }
}

#[tonic::async_trait]
impl NotesService for NotesHandler {
    async fn list_notes(
        &self,
        r: Request<pb::ListNotesRequest>,
    ) -> Result<Response<pb::ListNotesResponse>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.list_notes(&user, r.into_inner()).await?,
        ))
    }

    async fn get_note(&self, r: Request<pb::GetNoteRequest>) -> Result<Response<pb::Note>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.get_note(&user, &r.into_inner().id).await?,
        ))
    }

    async fn create_note(
        &self,
        r: Request<pb::CreateNoteRequest>,
    ) -> Result<Response<pb::Note>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.create_note(&user, r.into_inner()).await?,
        ))
    }

    async fn update_note(
        &self,
        r: Request<pb::UpdateNoteRequest>,
    ) -> Result<Response<pb::Note>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.update_note(&user, r.into_inner()).await?,
        ))
    }

    async fn delete_note(
        &self,
        r: Request<pb::DeleteNoteRequest>,
    ) -> Result<Response<pb::DeleteNoteResponse>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.delete_note(&user, &r.into_inner().id).await?,
        ))
    }

    async fn list_versions(
        &self,
        r: Request<pb::ListVersionsRequest>,
    ) -> Result<Response<pb::ListVersionsResponse>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz
                .list_versions(&user, &r.into_inner().note_id)
                .await?,
        ))
    }

    async fn get_version(
        &self,
        r: Request<pb::GetVersionRequest>,
    ) -> Result<Response<pb::NoteVersion>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.get_version(&user, r.into_inner()).await?,
        ))
    }

    async fn restore_version(
        &self,
        r: Request<pb::RestoreVersionRequest>,
    ) -> Result<Response<pb::Note>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.restore_version(&user, r.into_inner()).await?,
        ))
    }

    async fn list_tags(
        &self,
        r: Request<pb::ListTagsRequest>,
    ) -> Result<Response<pb::ListTagsResponse>, Status> {
        let user = user_id_from_metadata(r.metadata())?;
        Ok(Response::new(
            self.biz.list_tags(&user, &r.into_inner().org_id).await?,
        ))
    }
}
