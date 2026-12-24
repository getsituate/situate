use situate_sync_protocol::{CopyCatalogPage, CopyCatalogRequest, MAX_COPY_CATALOG_BYTES};

use super::{RecordError, Records};

impl Records<'_> {
    #[cfg_attr(
        not(any(test, target_vendor = "apple", windows)),
        expect(
            dead_code,
            reason = "Copy selection is not connected to the app interface."
        )
    )]
    pub(crate) async fn list_copies(
        &self,
        request: CopyCatalogRequest,
    ) -> Result<CopyCatalogPage, RecordError> {
        let bytes = self
            .post(
                request.scope().service,
                request.encode(),
                false,
                MAX_COPY_CATALOG_BYTES,
            )
            .await?;
        CopyCatalogPage::decode(request, &bytes).map_err(|_| RecordError::ReadFailed)
    }
}
