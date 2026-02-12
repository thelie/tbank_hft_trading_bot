use tonic::metadata::MetadataValue;
use tonic::service::Interceptor;
use tonic::transport::{Channel, ClientTlsConfig};
use tonic::{Request, Status};

use crate::config::AppConfig;
use crate::error::{BotError, Result};
use crate::proto;

/// Auth interceptor that attaches Bearer token to every gRPC request.
#[derive(Clone)]
pub struct AuthInterceptor {
    token: MetadataValue<tonic::metadata::Ascii>,
    app_name: MetadataValue<tonic::metadata::Ascii>,
}

impl AuthInterceptor {
    pub fn new(token: &str, app_name: &str) -> Result<Self> {
        let token_value = format!("Bearer {token}")
            .parse()
            .map_err(|_| BotError::Config("Invalid API token format".into()))?;
        let app_name_value = app_name
            .parse()
            .map_err(|_| BotError::Config("Invalid app name".into()))?;
        Ok(Self {
            token: token_value,
            app_name: app_name_value,
        })
    }
}

impl Interceptor for AuthInterceptor {
    fn call(&mut self, mut request: Request<()>) -> std::result::Result<Request<()>, Status> {
        request
            .metadata_mut()
            .insert("authorization", self.token.clone());
        request
            .metadata_mut()
            .insert("x-app-name", self.app_name.clone());
        Ok(request)
    }
}

/// Creates a gRPC channel with TLS to the T-Bank API endpoint.
pub async fn create_channel(endpoint: &str) -> Result<Channel> {
    let tls = ClientTlsConfig::new().with_enabled_roots();

    let channel = Channel::from_shared(endpoint.to_string())
        .map_err(|e| BotError::Config(format!("Invalid endpoint: {e}")))?
        .tls_config(tls)?
        .connect()
        .await?;

    Ok(channel)
}

/// Convenience struct holding all service clients.
pub struct TBankClients {
    pub instruments: proto::instruments_service_client::InstrumentsServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
    pub market_data: proto::market_data_service_client::MarketDataServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
    pub market_data_stream: proto::market_data_stream_service_client::MarketDataStreamServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
    pub orders: proto::orders_service_client::OrdersServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
    pub orders_stream: proto::orders_stream_service_client::OrdersStreamServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
    pub operations: proto::operations_service_client::OperationsServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
    pub users: proto::users_service_client::UsersServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
    pub sandbox: proto::sandbox_service_client::SandboxServiceClient<
        tonic::service::interceptor::InterceptedService<Channel, AuthInterceptor>,
    >,
}

impl TBankClients {
    pub async fn connect(config: &AppConfig) -> Result<Self> {
        let token = AppConfig::api_token()?;
        let interceptor = AuthInterceptor::new(&token, &config.api.app_name)?;
        let channel = create_channel(&config.api.endpoint).await?;

        Ok(Self {
            instruments: proto::instruments_service_client::InstrumentsServiceClient::with_interceptor(
                channel.clone(),
                interceptor.clone(),
            ),
            market_data: proto::market_data_service_client::MarketDataServiceClient::with_interceptor(
                channel.clone(),
                interceptor.clone(),
            ),
            market_data_stream:
                proto::market_data_stream_service_client::MarketDataStreamServiceClient::with_interceptor(
                    channel.clone(),
                    interceptor.clone(),
                ),
            orders: proto::orders_service_client::OrdersServiceClient::with_interceptor(
                channel.clone(),
                interceptor.clone(),
            ),
            orders_stream: proto::orders_stream_service_client::OrdersStreamServiceClient::with_interceptor(
                channel.clone(),
                interceptor.clone(),
            ),
            operations: proto::operations_service_client::OperationsServiceClient::with_interceptor(
                channel.clone(),
                interceptor.clone(),
            ),
            users: proto::users_service_client::UsersServiceClient::with_interceptor(
                channel.clone(),
                interceptor.clone(),
            ),
            sandbox: proto::sandbox_service_client::SandboxServiceClient::with_interceptor(
                channel,
                interceptor,
            ),
        })
    }
}
