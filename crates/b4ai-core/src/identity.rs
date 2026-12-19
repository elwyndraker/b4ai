/// Signs the browser's requests so sites can check which agent sent them
/// (Web Bot Auth). The key never reaches the page or the AI.
pub trait RequestSigner: Send + Sync {
    /// Headers to add to a request for `url`; empty when it is not signed
    /// (not http or https).
    fn sign(&self, url: &str) -> Vec<(String, String)>;
}
