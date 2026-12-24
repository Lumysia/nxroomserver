use nxroomserver::npln::proto::google::rpc;
use nxroomserver::npln::proto::nn::npln::errdetails::{NError, n_error::DetailCodeType};
use nxroomserver::npln::proto::nn::npln::ikaros::v1::competition_service_client as ikaros;
use nxroomserver::npln::proto::nn::npln::timber::v1 as pb;
use prost::Message;
use tonic::Code;

mod support;
use support::*;

#[tokio::test]
async fn an_error_carries_the_detail_a_game_reads_and_every_reply_its_kind() {
    let server = serve().await;
    let player = sign_in(server.address.port(), 0x21, 0xaa).await;
    let mut client = ikaros::CompetitionServiceClient::new(player.channel.clone());
    let ask = pb::GetCompetitionRequest {
        name: "tenants/current/competitions/none".into(),
        view: 0,
    };
    let none = client
        .get_competition(call(ask, SV, Some(&player.access)))
        .await
        .unwrap_err();
    assert_eq!(none.code(), Code::NotFound);
    assert_eq!(none.metadata().get("npln-grpc-type").unwrap(), "Unary");
    let status = rpc::Status::decode(none.details()).unwrap();
    assert_eq!((status.code, status.message.as_str()), (5, none.message()));
    assert_eq!(
        status.details[0].type_url,
        "type.googleapis.com/nn.npln.errdetails.NError"
    );
    let error = NError::decode(&status.details[0].value[..]).unwrap();
    assert_eq!(error.trace_id.len(), 32);
    assert_eq!(
        error.detail_code_type,
        Some(DetailCodeType::NotFoundDetailCode(0))
    );

    let ask = pb::CreateCompetitionRequest {
        competition: Some(pb::Competition::default()),
        competition_id: "cup".into(),
        ..Default::default()
    };
    let made = client
        .create_competition(call(ask, SV, Some(&player.access)))
        .await
        .unwrap();
    assert_eq!(made.metadata().get("npln-grpc-type").unwrap(), "Unary");
    assert_eq!(made.get_ref().competition_alias.len(), 8);

    let ask = pb::ReceiveCompetitionNotificationRequest {
        name: "tenants/current/competitions/cup/participants/current/notification".into(),
    };
    let watched = client
        .receive_competition_notification(call(ask, SV, Some(&player.access)))
        .await;
    let kind = match &watched {
        Ok(reply) => reply.metadata().get("npln-grpc-type").cloned(),
        Err(status) => status.metadata().get("npln-grpc-type").cloned(),
    };
    assert_eq!(kind.unwrap(), "ServerStreaming");
}
