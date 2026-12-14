// tonic::Status is large by design.
#![allow(clippy::result_large_err)]
// Raised by tonic/prost-generated code, which we cannot edit.
#![allow(clippy::double_must_use)]

pub mod pb {
    pub mod service {
        pub mod notes {
            tonic::include_proto!("service.notes");
        }
        pub mod identity {
            tonic::include_proto!("service.identity");
        }
    }
    pub mod common {
        pub mod base {
            tonic::include_proto!("common.base");
        }
    }
    pub mod shared {
        pub mod organization {
            tonic::include_proto!("shared.organization");
        }
        pub mod user {
            tonic::include_proto!("shared.user");
        }
    }
}

pub mod config;
pub mod converters;
pub mod handler;
pub mod manager;
