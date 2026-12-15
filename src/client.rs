use crate::auth::Session;
use crate::error::{Error, Result};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub time: String,
    pub weight_kg: f64,
    pub fat_pct: Option<f64>,
    pub muscle: Option<f64>,
    pub water_pct: Option<f64>,
    pub visceral_fat: Option<f64>,
    pub height_cm: Option<f64>,
    pub bmi: Option<f64>,
    pub bone_kg: Option<f64>,
    pub metabolism: Option<f64>,
    pub protein_pct: Option<f64>,
    pub muscle_age: Option<f64>,
    pub body_score: Option<f64>,
    pub impedance: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DailyReading {
    pub date: String,
    pub weight_kg: f64,
    pub fat_pct: Option<f64>,
    pub muscle: Option<f64>,
    pub water_pct: Option<f64>,
    pub visceral_fat: Option<f64>,
    pub height_cm: Option<f64>,
    pub bmi: Option<f64>,
    pub bone_kg: Option<f64>,
    pub metabolism: Option<f64>,
    pub protein_pct: Option<f64>,
    pub muscle_age: Option<f64>,
    pub body_score: Option<f64>,
    pub impedance: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FamilyMember {
    pub id: i64,
    pub nickname: String,
    pub height: Option<i64>,
}

pub struct Client {
    http: reqwest::Client,
    base_url: String,
    session: Session,
}

impl Client {
    pub fn new(http: reqwest::Client, session: Session) -> Self {
        let base_url = format!("https://{}", session.host);
        Self {
            http,
            base_url,
            session,
        }
    }

    pub fn with_base_url(
        http: reqwest::Client,
        base_url: impl Into<String>,
        session: Session,
    ) -> Self {
        Self {
            http,
            base_url: base_url.into(),
            session,
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub async fn family_members(&self) -> Result<Vec<FamilyMember>> {
        let url = format!("{}/huami.health.scale.familymember.get.json", self.base_url);
        let resp = self
            .http
            .post(url)
            .header("apptoken", &self.session.app_token)
            .form(&[("fuid", "all"), ("userid", self.session.user_id.as_str())])
            .send()
            .await?;
        if matches!(
            resp.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            return Err(Error::Unauthorized);
        }
        let resp = resp.error_for_status()?;
        let payload: FamilyResponse = resp.json().await?;
        Ok(payload
            .data
            .map(|d| d.list)
            .unwrap_or_default()
            .into_iter()
            .map(|m| FamilyMember {
                id: m.fuid,
                nickname: m.nickname,
                height: m.height,
            })
            .collect())
    }

    pub async fn readings(&self, member_id: i64) -> Result<Vec<Reading>> {
        let mut by_ts: BTreeMap<i64, Reading> = BTreeMap::new();
        let mut ts = OffsetDateTime::now_utc().unix_timestamp();
        let mut seen = HashSet::new();

        while ts > 0 && seen.insert(ts) {
            let url = format!(
                "{}/users/{}/members/{}/weightRecords?limit=200&toTime={}",
                self.base_url, self.session.user_id, member_id, ts
            );
            let resp = self
                .http
                .get(url)
                .header("apptoken", &self.session.app_token)
                .send()
                .await?;
            if matches!(
                resp.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) {
                return Err(Error::Unauthorized);
            }
            let resp = resp.error_for_status()?;
            let page: WeightRecordsResponse = resp.json().await?;
            parse_items(page.items, &mut by_ts);
            ts = page.next.unwrap_or(0);
        }

        if by_ts.is_empty() {
            return Err(Error::NoReadings);
        }
        Ok(by_ts.into_values().collect())
    }
}

fn positive_round2(value: Option<f64>) -> Option<f64> {
    value
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| (v * 100.0).round() / 100.0)
}

pub(crate) fn parse_items(items: Vec<WeightItem>, out: &mut BTreeMap<i64, Reading>) {
    for item in items {
        if item.weight_type.unwrap_or(0) != 0 {
            continue;
        }
        let Some(ts) = item.generated_time else {
            continue;
        };
        let Ok(dt) = OffsetDateTime::from_unix_timestamp(ts) else {
            continue;
        };
        let Ok(iso) = dt.format(&Rfc3339) else {
            continue;
        };
        let Some(summary) = item.summary else {
            continue;
        };
        let Some(weight_kg) = positive_round2(summary.weight) else {
            continue;
        };
        out.insert(
            ts,
            Reading {
                time: iso,
                weight_kg,
                fat_pct: positive_round2(summary.fat_rate),
                muscle: positive_round2(summary.muscle_rate),
                water_pct: positive_round2(summary.body_water_rate),
                visceral_fat: positive_round2(summary.visceral_fat),
                height_cm: positive_round2(summary.height),
                bmi: positive_round2(summary.bmi),
                bone_kg: positive_round2(summary.bone_mass),
                metabolism: positive_round2(summary.metabolism),
                protein_pct: positive_round2(summary.protein_ratio),
                muscle_age: positive_round2(summary.muscle_age),
                body_score: positive_round2(summary.body_score),
                impedance: positive_round2(summary.impedance),
            },
        );
    }
}

fn avg(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let mut sum = 0.0;
    let mut count = 0_usize;
    for v in values.flatten() {
        sum += v;
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some((sum * 100.0 / count as f64).round() / 100.0)
    }
}

pub fn aggregate_daily(readings: &[Reading]) -> Vec<DailyReading> {
    let mut grouped: BTreeMap<&str, Vec<&Reading>> = BTreeMap::new();
    for reading in readings {
        if let Some(date) = reading.time.get(..10) {
            grouped.entry(date).or_default().push(reading);
        }
    }
    grouped
        .into_iter()
        .map(|(date, list)| DailyReading {
            date: date.to_owned(),
            weight_kg: avg(list.iter().map(|r| Some(r.weight_kg))).unwrap_or(0.0),
            fat_pct: avg(list.iter().map(|r| r.fat_pct)),
            muscle: avg(list.iter().map(|r| r.muscle)),
            water_pct: avg(list.iter().map(|r| r.water_pct)),
            visceral_fat: avg(list.iter().map(|r| r.visceral_fat)),
            height_cm: avg(list.iter().map(|r| r.height_cm)),
            bmi: avg(list.iter().map(|r| r.bmi)),
            bone_kg: avg(list.iter().map(|r| r.bone_kg)),
            metabolism: avg(list.iter().map(|r| r.metabolism)),
            protein_pct: avg(list.iter().map(|r| r.protein_pct)),
            muscle_age: avg(list.iter().map(|r| r.muscle_age)),
            body_score: avg(list.iter().map(|r| r.body_score)),
            impedance: avg(list.iter().map(|r| r.impedance)),
        })
        .collect()
}

#[derive(Deserialize)]
struct FamilyResponse {
    data: Option<FamilyData>,
}

#[derive(Deserialize)]
struct FamilyData {
    #[serde(default)]
    list: Vec<RawFamilyMember>,
}

#[derive(Deserialize)]
struct RawFamilyMember {
    fuid: i64,
    #[serde(default)]
    nickname: String,
    height: Option<i64>,
}

#[derive(Deserialize)]
struct WeightRecordsResponse {
    #[serde(default)]
    items: Vec<WeightItem>,
    next: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct WeightItem {
    #[serde(rename = "generatedTime")]
    pub(crate) generated_time: Option<i64>,
    #[serde(rename = "weightType")]
    pub(crate) weight_type: Option<i64>,
    pub(crate) summary: Option<WeightSummary>,
}

#[derive(Deserialize)]
pub(crate) struct WeightSummary {
    pub(crate) weight: Option<f64>,
    #[serde(rename = "fatRate")]
    pub(crate) fat_rate: Option<f64>,
    #[serde(rename = "muscleRate")]
    pub(crate) muscle_rate: Option<f64>,
    #[serde(rename = "bodyWaterRate")]
    pub(crate) body_water_rate: Option<f64>,
    #[serde(rename = "visceralFat")]
    pub(crate) visceral_fat: Option<f64>,
    pub(crate) height: Option<f64>,
    pub(crate) bmi: Option<f64>,
    #[serde(rename = "boneMass")]
    pub(crate) bone_mass: Option<f64>,
    pub(crate) metabolism: Option<f64>,
    #[serde(rename = "proteinRatio")]
    pub(crate) protein_ratio: Option<f64>,
    #[serde(rename = "muscleAge")]
    pub(crate) muscle_age: Option<f64>,
    #[serde(rename = "bodyScore")]
    pub(crate) body_score: Option<f64>,
    pub(crate) impedance: Option<f64>,
}
