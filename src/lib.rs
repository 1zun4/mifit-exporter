pub mod auth;
pub mod client;
pub mod error;
pub mod export;

pub use auth::{Session, login_with_credentials, login_with_xiaomi_token, save_env};
pub use client::{Client, DailyReading, FamilyMember, Reading, aggregate_daily};
pub use error::{Error, Result};
pub use export::{Format, export_dir, write_readings};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{WeightItem, WeightSummary, parse_items};
    use std::collections::BTreeMap;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn filters_weight_type_and_averages_daily() {
        let mut by_ts = BTreeMap::new();
        parse_items(
            vec![
                WeightItem {
                    generated_time: Some(1_704_096_000),
                    weight_type: Some(0),
                    summary: Some(WeightSummary {
                        weight: Some(72.0),
                        fat_rate: Some(20.0),
                        muscle_rate: Some(55.0),
                        body_water_rate: Some(56.0),
                        visceral_fat: Some(8.0),
                        height: Some(178.0),
                        bmi: Some(22.7),
                        bone_mass: Some(2.9),
                        metabolism: Some(1520.0),
                        protein_ratio: Some(20.1),
                        muscle_age: Some(24.0),
                        body_score: Some(88.0),
                        impedance: Some(460.0),
                    }),
                },
                WeightItem {
                    generated_time: Some(1_704_110_400),
                    weight_type: Some(0),
                    summary: Some(WeightSummary {
                        weight: Some(74.0),
                        fat_rate: Some(0.0),
                        muscle_rate: None,
                        body_water_rate: None,
                        visceral_fat: None,
                        height: None,
                        bmi: None,
                        bone_mass: None,
                        metabolism: None,
                        protein_ratio: None,
                        muscle_age: None,
                        body_score: None,
                        impedance: None,
                    }),
                },
                WeightItem {
                    generated_time: Some(1_704_114_000),
                    weight_type: Some(3),
                    summary: Some(WeightSummary {
                        weight: Some(999.0),
                        fat_rate: None,
                        muscle_rate: None,
                        body_water_rate: None,
                        visceral_fat: None,
                        height: None,
                        bmi: None,
                        bone_mass: None,
                        metabolism: None,
                        protein_ratio: None,
                        muscle_age: None,
                        body_score: None,
                        impedance: None,
                    }),
                },
            ],
            &mut by_ts,
        );
        let readings: Vec<Reading> = by_ts.into_values().collect();
        assert_eq!(readings.len(), 2);
        assert!(readings[1].fat_pct.is_none());

        let daily = aggregate_daily(&readings);
        assert_eq!(daily.len(), 1);
        assert_eq!(daily[0].date, "2024-01-01");
        assert_eq!(daily[0].weight_kg, 73.0);
        assert_eq!(daily[0].fat_pct, Some(20.0));
    }

    #[test]
    fn session_debug_redacts_tokens() {
        let session = Session::from_token(
            "12345:secret-app-token",
            None,
            Some("99:secret-pass-token".to_owned()),
            Some("dev123".to_owned()),
        )
        .unwrap();
        let rendered = format!("{session:?}");
        assert!(!rendered.contains("secret-app-token"));
        assert!(!rendered.contains("secret-pass-token"));
        assert!(rendered.contains("12345"));
    }

    #[tokio::test]
    async fn client_paginates_weight_records() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/42/members/-1/weightRecords"))
            .and(header("apptoken", "tok"))
            .and(query_param("limit", "200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "items": [{
                    "generatedTime": 1_704_096_000,
                    "weightType": 0,
                    "summary": { "weight": 75.5, "fatRate": 21.2 }
                }],
                "next": 0
            })))
            .mount(&server)
            .await;

        let session = Session::from_token("42:tok", None, None, None).unwrap();
        let client = Client::with_base_url(reqwest::Client::new(), server.uri(), session);
        let readings = client.readings(-1).await.unwrap();
        assert_eq!(readings.len(), 1);
        assert_eq!(readings[0].weight_kg, 75.5);
        assert_eq!(readings[0].fat_pct, Some(21.2));
    }
}
