//! IMVDb (<https://imvdb.com>, the Internet Music Video Database) metadata
//! provider extension for LisekMovie.
//!
//! Music videos live in film libraries ("Artist - Song.mkv"), so this
//! provider answers film questions only; series get nothing. A free API key
//! (`https://imvdb.com/developers`) goes in Admin → Plugins and is sent as
//! the `IMVDB-APP-KEY` header.
//!
//! - search: `GET /api/v1/search/videos?q={query}`
//! - details: `GET /api/v1/video/{id}?include=credits,featured,sources,countries,popularity`
//!
//! A match fills `imvdb_id`, the title as `Artist - Song`, the year, the
//! genre "Music Video", the directors' names (`fields.directors`) and the
//! video's still as poster and backdrop.

#![cfg_attr(
    not(test),
    warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use async_trait::async_trait;
use lisek_plugin_api::{
    MediaKind, MetadataProvider, MovieQuery, ProviderCandidate, ProviderError, ProviderMatch,
    SeriesQuery, extended, lenient, net, normalize_query_title,
};
use serde::Deserialize;

const DEFAULT_BASE_URL: &str = "https://imvdb.com/api/v1";
/// Parts of a video's record asked for with it (one request).
const INCLUDE: &str = "credits,featured,sources,countries,popularity";

#[derive(Debug, Clone, Default, Deserialize)]
struct RawArtist {
    #[serde(default, deserialize_with = "lenient::string")]
    name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawImage {
    /// Original size.
    #[serde(default, deserialize_with = "lenient::text")]
    o: Option<String>,
    /// Large.
    #[serde(default, deserialize_with = "lenient::text")]
    l: Option<String>,
    /// Small.
    #[serde(default, deserialize_with = "lenient::text")]
    s: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawCrew {
    #[serde(default, deserialize_with = "lenient::string")]
    entity_name: String,
    #[serde(default, deserialize_with = "lenient::string")]
    position_name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawCredits {
    #[serde(default, deserialize_with = "lenient::list")]
    crew: Vec<RawCrew>,
}

/// Where the video can be watched (`include=sources`).
#[derive(Debug, Clone, Default, Deserialize)]
struct RawSource {
    #[serde(default, deserialize_with = "lenient::string")]
    source: String,
    #[serde(default, deserialize_with = "lenient::string")]
    source_data: String,
    #[serde(default, deserialize_with = "lenient::boolean")]
    is_primary: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawCountry {
    #[serde(default, deserialize_with = "lenient::string")]
    name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawPopularity {
    #[serde(default, deserialize_with = "lenient::int")]
    views_all_time: Option<i64>,
}

/// One music video.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ImvdbVideo {
    pub id: u64,
    #[serde(default, deserialize_with = "lenient::string")]
    song_title: String,
    #[serde(default, deserialize_with = "lenient::int")]
    year: Option<i32>,
    #[serde(default, deserialize_with = "lenient::list")]
    artists: Vec<RawArtist>,
    #[serde(default)]
    image: RawImage,
    #[serde(default, deserialize_with = "lenient::text")]
    version_name: Option<String>,
    #[serde(default, deserialize_with = "lenient::object")]
    credits: Option<RawCredits>,
    #[serde(default, deserialize_with = "lenient::list")]
    featured_artists: Vec<RawArtist>,
    #[serde(default, deserialize_with = "lenient::list")]
    sources: Vec<RawSource>,
    #[serde(default, deserialize_with = "lenient::list")]
    countries: Vec<RawCountry>,
    #[serde(default, deserialize_with = "lenient::object")]
    popularity: Option<RawPopularity>,
    #[serde(default, deserialize_with = "lenient::text")]
    aspect_ratio: Option<String>,
    #[serde(default, deserialize_with = "lenient::text")]
    production_status: Option<String>,
}

impl ImvdbVideo {
    /// `Artist - Song` (`Artist - Song (Version)` for alternate cuts).
    pub fn display_title(&self) -> String {
        let artists: Vec<&str> = self
            .artists
            .iter()
            .map(|a| a.name.trim())
            .filter(|a| !a.is_empty())
            .collect();
        let mut title = if artists.is_empty() {
            self.song_title.trim().to_string()
        } else {
            format!("{} - {}", artists.join(", "), self.song_title.trim())
        };
        if let Some(version) = self
            .version_name
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            title.push_str(&format!(" ({version})"));
        }
        title
    }

    fn directors(&self) -> Vec<String> {
        self.credits
            .iter()
            .flat_map(|c| c.crew.iter())
            .filter(|c| c.position_name.eq_ignore_ascii_case("director"))
            .map(|c| c.entity_name.clone())
            .collect()
    }

    fn attach_extended(&self, fields: &mut serde_json::Value) {
        let crew: Vec<_> = self
            .credits
            .iter()
            .flat_map(|c| c.crew.iter())
            .map(|c| serde_json::json!({ "role": c.position_name, "name": c.entity_name }))
            .collect();
        extended::attach(fields, "staff", serde_json::json!(crew));
        let videos: Vec<_> = self
            .sources
            .iter()
            .filter(|s| !s.source_data.is_empty())
            .map(|s| serde_json::json!({ "site": s.source, "id": s.source_data, "primary": s.is_primary }))
            .collect();
        extended::attach(fields, "videos", serde_json::json!(videos));
        let names =
            |artists: &[RawArtist]| artists.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        extended::attach(
            fields,
            "facts",
            serde_json::json!({
                "song": self.song_title,
                "artists": names(&self.artists),
                "featured_artists": names(&self.featured_artists),
                "countries": self.countries.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
                "aspect_ratio": self.aspect_ratio,
                "production_status": self.production_status,
                "views": self.popularity.as_ref().and_then(|p| p.views_all_time),
            }),
        );
    }

    fn to_match(&self, with_title: bool) -> ProviderMatch {
        let mut fields = serde_json::json!({
            "imvdb_id": self.id,
            "overview": "",
            "genres": ["Music Video"],
            "directors": self.directors(),
        });
        self.attach_extended(&mut fields);
        if with_title {
            fields["title"] = serde_json::json!(self.display_title());
            fields["year"] = serde_json::json!(self.year);
        }
        let still = self.image.o.clone().or_else(|| self.image.l.clone());
        ProviderMatch {
            poster_url: self.image.l.clone().or_else(|| still.clone()),
            backdrop_url: still,
            fields,
            ..ProviderMatch::default()
        }
    }
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default, deserialize_with = "lenient::list")]
    results: Vec<ImvdbVideo>,
}

/// HTTP client of the IMVDb API. `base_url` is injectable for tests.
pub struct ImvdbClient {
    http: reqwest::Client,
    api_key: String,
    base_url: String,
}

impl ImvdbClient {
    pub fn with_base_url(api_key: impl Into<String>, base_url: impl Into<String>) -> Self {
        Self {
            http: net::client(),
            api_key: api_key.into(),
            base_url: base_url.into(),
        }
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<T>, ProviderError> {
        let response = self
            .http
            .get(format!("{}{path}", self.base_url))
            .header("IMVDB-APP-KEY", &self.api_key)
            .header("Accept", "application/json")
            .query(query)
            .send()
            .await
            .map_err(net::request_error)?;
        match net::check(response)? {
            Some(response) => net::json(response).await.map(Some),
            None => Ok(None),
        }
    }

    pub async fn search(&self, query: &str) -> Result<Vec<ImvdbVideo>, ProviderError> {
        let found: Option<SearchResponse> = self.get("/search/videos", &[("q", query)]).await?;
        Ok(found.map(|f| f.results).unwrap_or_default())
    }

    pub async fn video(&self, id: u64) -> Result<Option<ImvdbVideo>, ProviderError> {
        self.get(&format!("/video/{id}"), &[("include", INCLUDE)])
            .await
    }
}

/// The [`MetadataProvider`] for `"imvdb"`.
pub struct ImvdbProvider {
    client: ImvdbClient,
}

impl ImvdbProvider {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_base_url(api_key, DEFAULT_BASE_URL)
    }

    pub fn with_base_url(api_key: impl Into<String>, base_url: impl Into<String>) -> Self {
        Self {
            client: ImvdbClient::with_base_url(api_key, base_url),
        }
    }
}

#[async_trait]
impl MetadataProvider for ImvdbProvider {
    fn provider_key(&self) -> &'static str {
        "imvdb"
    }

    /// Strict: the file name (`Artist - Song`) must equal the video's
    /// title after normalization, so a feature film never becomes a music
    /// video. The year may differ by one: a file often carries the song's
    /// year, not the video's.
    async fn find_movie(
        &self,
        query: &MovieQuery<'_>,
        _lang: &str,
    ) -> Result<Option<ProviderMatch>, ProviderError> {
        let wanted = normalize_query_title(query.title);
        let found = self.client.search(query.title).await?;
        let same_title: Vec<_> = found
            .into_iter()
            .filter(|v| normalize_query_title(&v.display_title()) == wanted)
            .collect();
        let within = |years: i32| {
            same_title.iter().find(|v| {
                query
                    .year
                    .is_none_or(|y| v.year.is_some_and(|found| (found - y).abs() <= years))
            })
        };
        let Some(video) = within(0).or_else(|| within(1)) else {
            return Ok(None);
        };
        Ok(Some(video.to_match(false)))
    }

    async fn find_series(
        &self,
        _query: &SeriesQuery<'_>,
        _lang: &str,
    ) -> Result<Option<ProviderMatch>, ProviderError> {
        Ok(None)
    }

    async fn search(
        &self,
        kind: MediaKind,
        title: &str,
        year: Option<i32>,
        _lang: &str,
    ) -> Result<Vec<ProviderCandidate>, ProviderError> {
        if kind != MediaKind::Movie {
            return Ok(Vec::new());
        }
        Ok(self
            .client
            .search(title)
            .await?
            .into_iter()
            .filter(|v| year.is_none_or(|y| v.year.is_some_and(|found| (found - y).abs() <= 1)))
            .take(10)
            .map(|v| ProviderCandidate {
                provider_id: v.id.to_string(),
                title: v.display_title(),
                year: v.year,
                overview: String::new(),
                poster_url: v.image.s.clone().or_else(|| v.image.l.clone()),
            })
            .collect())
    }

    async fn lookup(
        &self,
        kind: MediaKind,
        provider_id: &str,
        _lang: &str,
    ) -> Result<Option<ProviderMatch>, ProviderError> {
        if kind != MediaKind::Movie {
            return Ok(None);
        }
        let Ok(id) = provider_id.trim().parse::<u64>() else {
            return Ok(None);
        };
        Ok(self.client.video(id).await?.map(|v| v.to_match(true)))
    }

    fn capabilities(&self) -> &'static [extended::Capability] {
        const ALL: &[extended::Capability] = &[
            extended::free("staff"),
            extended::free("videos"),
            extended::free("facts"),
        ];
        ALL
    }

    async fn check(&self) -> Result<(), ProviderError> {
        self.client.search("a").await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lisek_plugin_api::DirectId;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn video() -> serde_json::Value {
        serde_json::json!({
            "id": 121779770452u64, "song_title": "Shake It Off", "year": 2014,
            "artists": [{ "name": "Taylor Swift" }],
            "image": { "o": "https://img/o.jpg", "l": "https://img/l.jpg", "s": "https://img/s.jpg" },
            "credits": { "crew": [{ "entity_name": "Mark Romanek", "position_name": "Director" },
                                  { "entity_name": "Someone", "position_name": "Producer" }] }
        })
    }

    #[tokio::test]
    async fn search_lookup_and_strict_match() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/videos"))
            .and(header("IMVDB-APP-KEY", "k"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "results": [video()] })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/video/121779770452"))
            .and(query_param("include", INCLUDE))
            .respond_with(ResponseTemplate::new(200).set_body_json(video()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/video/1"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let provider = ImvdbProvider::with_base_url("k", server.uri());

        let found = provider
            .search(MediaKind::Movie, "shake it off", None, "en")
            .await
            .unwrap();
        assert_eq!(
            (found[0].title.as_str(), found[0].year),
            ("Taylor Swift - Shake It Off", Some(2014))
        );
        assert!(
            provider
                .search(MediaKind::Series, "shake it off", None, "en")
                .await
                .unwrap()
                .is_empty()
        );

        let matched = provider
            .find_movie(
                &MovieQuery {
                    title: "Taylor Swift - Shake It Off",
                    year: None,
                },
                "en",
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(matched.fields["imvdb_id"], 121779770452u64);
        assert!(
            provider
                .find_movie(
                    &MovieQuery {
                        title: "Shake",
                        year: None
                    },
                    "en"
                )
                .await
                .unwrap()
                .is_none()
        );

        let candidate = provider
            .lookup_by_id(
                MediaKind::Movie,
                &DirectId::Numeric("121779770452".into()),
                "en",
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(candidate.title, "Taylor Swift - Shake It Off");
        let details = provider
            .lookup(MediaKind::Movie, "121779770452", "en")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            details.fields["directors"],
            serde_json::json!(["Mark Romanek"])
        );
        assert!(
            provider
                .lookup(MediaKind::Movie, "1", "en")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_rejected_key_is_unauthorized() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let provider = ImvdbProvider::with_base_url("bad", server.uri());
        assert!(matches!(
            provider.search(MediaKind::Movie, "x", None, "en").await,
            Err(ProviderError::Unauthorized)
        ));
    }

    /// `include` parts: <https://imvdb.com/developers/api>. The names inside
    /// `sources`, `countries` and `popularity` are not verified with a real
    /// answer; anything else than expected is left out.
    #[tokio::test]
    async fn a_neighbouring_year_matches_and_extra_data_is_kept() {
        let mut odd = video();
        odd["year"] = serde_json::json!("2014");
        odd["sources"] = serde_json::json!([{ "source": "youtube", "source_data": "nfWlot6h_JM", "is_primary": true }, 7]);
        odd["countries"] = serde_json::json!("none");
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "results": [odd, { "song_title": "no id" }] }),
                ),
            )
            .mount(&server)
            .await;
        let provider = ImvdbProvider::with_base_url("k", server.uri());
        let ask = |year| {
            let provider = &provider;
            async move {
                let query = MovieQuery {
                    title: "Taylor Swift - Shake It Off",
                    year: Some(year),
                };
                provider.find_movie(&query, "en").await.unwrap()
            }
        };
        let found = ask(2015).await.unwrap();
        assert_eq!(
            found.fields[extended::KEY]["videos"][0]["id"],
            "nfWlot6h_JM"
        );
        assert!(ask(2019).await.is_none());
    }

    #[test]
    fn provider_key_is_imvdb() {
        assert_eq!(ImvdbProvider::new("k").provider_key(), "imvdb");
    }
}
