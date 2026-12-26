use crate::audio::{Format, Segment};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Clone, Default)]
struct Gate {
    partner: Option<usize>,
    open: f32,
    close: f32,
    look: usize,
    hold: usize,
    attack: f32,
    release: f32,
    gain: f32,
    remaining: usize,
    next: usize,
}

impl Gate {
    fn from(value: &Value, rate: u32, count: usize) -> Result<Self> {
        let d = &value["dynamics"];
        let ms = |key: &str, max: u64| {
            (d[key].as_u64().unwrap_or(0).min(max) * u64::from(rate) / 1000) as usize
        };
        let db = value["gate"].as_f64().unwrap_or(-100.).clamp(-100., 0.);
        let hysteresis = d["hysteresis"].as_f64().unwrap_or(0.).clamp(0., 24.);
        let partner = value["partner"].as_u64().map(|n| n as usize);
        ensure!(partner.is_none_or(|i| i < count), "Invalid stereo pair");
        Ok(Self {
            partner,
            open: 10f64.powf(db / 20.) as f32,
            close: 10f64.powf((db - hysteresis) / 20.) as f32,
            look: ms("preRoll", 500),
            hold: ms("hold", 1000),
            attack: 1. / ms("attack", 50).max(1) as f32,
            release: 1. / ms("release", 2000).max(1) as f32,
            ..Self::default()
        })
    }

    fn gain(&mut self, raw: &VecDeque<f32>, i: usize, n: usize) -> f32 {
        let peak = |offset: usize| {
            let x = raw[offset * n + i].abs();
            self.partner.map_or(x, |j| x.max(raw[offset * n + j].abs()))
        };
        // Retain the next peak to scan each look-ahead frame only once.
        let limit = (raw.len() / n).min(self.look + 1);
        while self.next < limit && peak(self.next) < self.open {
            self.next += 1;
        }
        let active = self.next < limit || (self.gain > 0. && peak(0) >= self.close);
        self.next = self.next.saturating_sub(1);
        if active || self.remaining > 0 {
            self.remaining = if active {
                self.hold
            } else {
                self.remaining - 1
            };
            self.gain = (self.gain + self.attack).min(1.);
        } else {
            self.gain = (self.gain - self.release).max(0.);
        }
        self.gain
    }
}

pub struct Bank {
    format: Format,
    gates: Vec<Option<Gate>>,
    delay: usize,
    raw: VecDeque<f32>,
    output: Vec<f32>,
}

impl Bank {
    pub fn new(format: Format) -> Self {
        Self {
            format,
            gates: vec![None; format.channels as usize],
            delay: 0,
            raw: VecDeque::new(),
            output: Vec::new(),
        }
    }

    pub fn configure(&mut self, data: &str) -> Result<()> {
        self.configure_at(data, 0)
    }
    pub fn configure_at(&mut self, data: &str, offset: usize) -> Result<()> {
        let all: Vec<Value> = serde_json::from_str(data)?;
        ensure!(
            all.len() >= offset + self.gates.len(),
            "Invalid channel count"
        );
        let mut values = all[offset..offset + self.gates.len()].to_vec();
        for v in &mut values {
            if let Some(i) = v["partner"].as_u64() {
                ensure!(i >= offset as u64, "Invalid stereo pair");
                v["partner"] = Value::from(i - offset as u64);
            }
        }
        ensure!(values.len() == self.gates.len(), "Invalid channel count");
        self.delay = 0;
        for (i, v) in values.iter().enumerate() {
            let mut gate = None;
            if v["dynamics"]["enabled"] == true {
                let mut g = Gate::from(v, self.format.rate, values.len())?;
                if let Some(old) = &self.gates[i] {
                    g.gain = old.gain;
                    g.remaining = old.remaining.min(g.hold);
                }
                self.delay = self.delay.max(g.look);
                gate = Some(g);
            }
            self.gates[i] = gate;
        }
        Ok(())
    }

    /// Forgets the look-ahead of a stream that broke off.
    pub fn reset(&mut self) {
        self.raw.clear();
    }

    pub fn buffered(&self) -> u64 {
        (self.raw.len() / self.gates.len()) as u64
    }

    fn process(&mut self, samples: &[f32], finish: bool) -> &[f32] {
        let n = self.gates.len();
        self.raw.extend(samples);
        self.output.clear();
        let keep = if finish { 0 } else { self.delay * n };
        while self.raw.len() > keep {
            for (i, gate) in self.gates.iter_mut().enumerate() {
                let x = self.raw[i];
                self.output.push(match gate {
                    None => x,
                    Some(g) => x * g.gain(&self.raw, i, n),
                });
            }
            self.raw.drain(..n);
        }
        &self.output
    }

    pub fn write(&mut self, segment: &mut Segment, samples: &[f32], finish: bool) -> Result<()> {
        ensure!(
            samples.len().is_multiple_of(self.gates.len()),
            "Incomplete frame"
        );
        if self.raw.is_empty() && self.gates.iter().all(Option::is_none) {
            return segment.write(samples);
        }
        segment.write(self.process(samples, finish))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linked_gate_preserves_onset_and_flushes_tail() -> Result<()> {
        let mut b = Bank::new(Format {
            channels: 2,
            rate: 1000,
            bits: 32,
        });
        let config = |partner| serde_json::json!({"partner":partner,"gate":-20,"dynamics":{"enabled":true,"attack":2,"hold":1,"release":2,"hysteresis":6,"preRoll":2}});
        b.configure(&serde_json::json!([config(1), config(0)]).to_string())?;
        let mut out = b.process(&[0.01; 6], false).to_vec();
        out.extend(b.process(
            &[0.01, 0.5, 0.01, 0.06, 0.01, 0.01, 0.01, 0.01, 0.01, 0.01],
            false,
        ));
        out.extend(b.process(&[], true));
        assert_eq!(
            out,
            [
                0., 0., 0.005, 0.005, 0.01, 0.01, 0.01, 0.5, 0.01, 0.06, 0.01, 0.01, 0.005, 0.005,
                0., 0.
            ]
        );
        Ok(())
    }
}
