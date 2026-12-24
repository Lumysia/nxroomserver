use nxroomserver::npln::proto::nn::npln::ugcstore::v1 as pb;
use pb::ugcstore_client::UgcstoreClient;
use tonic::Code;

mod support;
use support::*;

const TEAM: &str = "tenants/current/users/current/documents/team";

macro_rules! rpc {
    ($player:expr, $client:ident.$method:ident($message:expr)) => {
        $client
            .$method(call($message, SV, Some(&$player.access)))
            .await
            .map(tonic::Response::into_inner)
    };
}

fn write(operation_type: pb::write_operation::OperationType) -> pb::CommitDocumentsRequest {
    pb::CommitDocumentsRequest {
        write_operations: vec![pb::WriteOperation {
            operation_type: Some(operation_type),
        }],
        ..Default::default()
    }
}

fn share() -> pb::CreateDocumentShortAliasRequest {
    pb::CreateDocumentShortAliasRequest {
        document_short_alias: Some(pb::DocumentShortAlias {
            document: TEAM.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_shared_document_is_found_by_its_six_letter_code_in_the_next_room_too() {
    let first = serve().await;
    let mut kept = first.kept().unwrap();
    let lender = sign_in(first.address.port(), 0x1111, 0xa).await;
    let mut client = UgcstoreClient::new(lender.channel.clone());
    let put = write(pb::write_operation::OperationType::UpdateDocument(
        pb::UpdateDocumentRequest {
            document: Some(pb::Document {
                name: TEAM.into(),
                fields: Some(Default::default()),
                ..Default::default()
            }),
            ..Default::default()
        },
    ));
    rpc!(lender, client.commit_documents(put)).unwrap();
    let shared = rpc!(lender, client.create_document_short_alias(share())).unwrap();
    let code = shared.name.rsplit('/').next().unwrap().to_string();
    assert_eq!(
        shared.name,
        format!("tenants/{SV}/documentShortAliases/{code}")
    );
    assert_eq!(code.len(), 6);
    assert!(code.bytes().all(|b| b.is_ascii_uppercase()));
    assert_eq!(shared.document, format!("{}/documents/team", lender.user));
    let again = rpc!(lender, client.create_document_short_alias(share())).unwrap();
    assert_eq!(again, shared);

    let second = serve().await;
    while let Ok(record) = kept.try_recv() {
        assert!(second.keep(&record));
    }
    let asked = pb::GetDocumentShortAliasRequest {
        name: format!(
            "tenants/current/documentShortAliases/{}",
            code.to_lowercase()
        ),
    };
    let renter = sign_in(second.address.port(), 0x2222, 0xb).await;
    let mut other = UgcstoreClient::new(renter.channel.clone());
    let found = rpc!(renter, other.get_document_short_alias(asked.clone())).unwrap();
    assert_eq!(found, shared);
    let wanted = pb::GetDocumentRequest {
        name: found.document,
        ..Default::default()
    };
    rpc!(renter, other.get_document(wanted)).unwrap();

    let delete = write(pb::write_operation::OperationType::DeleteDocument(
        pb::DeleteDocumentRequest {
            name: TEAM.into(),
            ..Default::default()
        },
    ));
    rpc!(lender, client.commit_documents(delete)).unwrap();
    let gone = rpc!(lender, client.get_document_short_alias(asked));
    assert_eq!(gone.unwrap_err().code(), Code::NotFound);
}
