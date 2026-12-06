//! Downloads for the register library (`vt_app_core::library`): the index
//! and the maps that changed, from voltrus.id. Public, read-only files; sold
//! builds fetch them, source builds use the snapshot built in.

/// Whether this build downloads library updates.
pub const fn fetches() -> bool {
    cfg!(any(feature = "license", feature = "store"))
}

/// GET every URL in turn (blocking; call off the UI thread), one answer
/// each, in order. Builds that don't fetch answer an error for each.
pub fn fetch_all(urls: &[String]) -> Vec<Result<String, String>> {
    #[cfg(any(feature = "license", feature = "store"))]
    {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => return urls.iter().map(|_| Err(error.to_string())).collect(),
        };
        runtime.block_on(async {
            let client = match reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .user_agent(concat!("VoltrusTools/", env!("CARGO_PKG_VERSION")))
                .build()
            {
                Ok(client) => client,
                Err(error) => return urls.iter().map(|_| Err(error.to_string())).collect(),
            };
            let mut answers = Vec::with_capacity(urls.len());
            for url in urls {
                let answer = async {
                    let response = client
                        .get(url)
                        .send()
                        .await
                        .map_err(|error| error.to_string())?;
                    if !response.status().is_success() {
                        return Err(format!("{url} answered {}", response.status()));
                    }
                    response.text().await.map_err(|error| error.to_string())
                };
                answers.push(answer.await);
            }
            answers
        })
    }
    #[cfg(not(any(feature = "license", feature = "store")))]
    {
        urls.iter()
            .map(|_| Err("This build uses the register library built in.".to_owned()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_builds_never_download() {
        if !fetches() {
            let answers = fetch_all(&["https://voltrus.id/registers/library.json".to_owned()]);
            assert_eq!(answers.len(), 1);
            assert!(answers[0].is_err());
        }
    }
}
