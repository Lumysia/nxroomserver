#![allow(clippy::all, clippy::pedantic, dead_code, unused_qualifications)]

pub mod google {
    pub mod rpc {
        tonic::include_proto!("google.rpc");
    }
}

pub mod nn {
    pub mod npln {
        pub mod common {
            tonic::include_proto!("nn.npln.common");
        }
        pub mod errdetails {
            tonic::include_proto!("nn.npln.errdetails");
        }
        pub mod appconfig {
            pub mod v1 {
                tonic::include_proto!("nn.npln.appconfig.v1");
            }
        }
        pub mod auth {
            pub mod v1 {
                tonic::include_proto!("nn.npln.auth.v1");
            }
        }
        pub mod friends {
            pub mod v1 {
                tonic::include_proto!("nn.npln.friends.v1");
            }
        }
        pub mod gamesync {
            pub mod v1 {
                tonic::include_proto!("nn.npln.gamesync.v1");
            }
        }
        pub mod globalcounter {
            pub mod v1 {
                tonic::include_proto!("nn.npln.globalcounter.v1");
            }
        }
        pub mod hydro {
            pub mod v1 {
                tonic::include_proto!("nn.npln.hydro.v1");
            }
        }
        pub mod leaderboard {
            pub mod v1 {
                tonic::include_proto!("nn.npln.leaderboard.v1");
            }
        }
        pub mod maintenance {
            pub mod v1 {
                tonic::include_proto!("nn.npln.maintenance.v1");
            }
        }
        pub mod matchmaking {
            pub mod v1 {
                tonic::include_proto!("nn.npln.matchmaking.v1");
            }
        }
        pub mod ikaros {
            pub mod v1 {
                tonic::include_proto!("nn.npln.ikaros.v1");
            }
        }
        pub mod messaging {
            pub mod v1 {
                tonic::include_proto!("nn.npln.messaging.v1");
            }
        }
        pub mod timber {
            pub mod v1 {
                tonic::include_proto!("nn.npln.timber.v1");
            }
        }
        pub mod toyohr {
            pub mod v1 {
                tonic::include_proto!("nn.npln.toyohr.v1");
            }
        }
        pub mod ugcstore {
            pub mod v1 {
                tonic::include_proto!("nn.npln.ugcstore.v1");
            }
        }
    }
}
