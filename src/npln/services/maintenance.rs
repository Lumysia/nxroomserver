use tonic::Request;

use super::super::proto::nn::npln::maintenance::v1::{
    self as pb, subscribe_maintenance_schedules_response as reply,
};
use super::{KEEP_ALIVE, Reply, Stream, ok, stream};

pub struct MaintenanceService;

#[tonic::async_trait]
impl pb::maintenance_schedule_service_server::MaintenanceScheduleService for MaintenanceService {
    type SubscribeMaintenanceSchedulesStream = Stream<pb::SubscribeMaintenanceSchedulesResponse>;

    async fn subscribe_maintenance_schedules(
        &self,
        _request: Request<pb::SubscribeMaintenanceSchedulesRequest>,
    ) -> Reply<Self::SubscribeMaintenanceSchedulesStream> {
        ok(stream(|tx| async move {
            let beat = pb::SubscribeMaintenanceSchedulesResponse {
                response: Some(reply::Response::KeepAlive(pb::KeepAlive {})),
            };
            while tx.send(Ok(beat.clone())).await.is_ok() {
                tokio::time::sleep(KEEP_ALIVE).await;
            }
        }))
    }
}
