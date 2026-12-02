//! Standard MIDI File (format 0 / 1) -> chord progression.
//! Notes from all tracks are merged; events closer than 1/16 beat are quantised together,
//! every change of the sounding note set starts a new chord step. Rests extend the
//! previous chord. More than 6 simultaneous notes keep the lowest 5 + the highest.

use crate::chord_data::ChordStep;

#[derive(Clone, Debug)]
pub struct ParsedMidi {
    /// Tempo from the first tempo meta event (120 if none)
    pub bpm: f32,
    pub steps: Vec<ChordStep>,
}

const MAX_NOTES: usize = 6;

pub fn parse_smf(bytes: &[u8]) -> Result<ParsedMidi, String> {
    let smf = midly::Smf::parse(bytes).map_err(|e| format!("MIDI parse error: {e}"))?;
    let tpb = match smf.header.timing {
        midly::Timing::Metrical(t) => t.as_int() as f32,
        midly::Timing::Timecode(..) => return Err("SMPTE-timed MIDI files are not supported".into()),
    };

    // (absolute tick, note, on?)
    let mut events: Vec<(u64, u8, bool)> = Vec::new();
    let mut tempo_us: Option<u32> = None;
    for track in &smf.tracks {
        let mut tick = 0u64;
        for ev in track {
            tick += ev.delta.as_int() as u64;
            match ev.kind {
                midly::TrackEventKind::Midi { message, channel } => {
                    if channel.as_int() == 9 {
                        continue; // GM drums carry no harmony
                    }
                    match message {
                        midly::MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                            events.push((tick, key.as_int(), true))
                        }
                        midly::MidiMessage::NoteOn { key, .. } | midly::MidiMessage::NoteOff { key, .. } => {
                            events.push((tick, key.as_int(), false))
                        }
                        _ => {}
                    }
                }
                midly::TrackEventKind::Meta(midly::MetaMessage::Tempo(t)) if tempo_us.is_none() => {
                    tempo_us = Some(t.as_int());
                }
                _ => {}
            }
        }
    }
    if events.is_empty() {
        return Err("no notes in the MIDI file".into());
    }
    // offs before ons at the same tick so a re-struck note is not dropped
    events.sort_by_key(|e| (e.0, e.2));

    // Quantise: events within 1/16 beat of a group's first event join that group
    let window = (tpb / 16.0).max(1.0) as u64;
    let mut groups: Vec<(u64, Vec<(u8, bool)>)> = Vec::new();
    for (tick, key, on) in events {
        match groups.last_mut() {
            Some((t0, g)) if tick - *t0 <= window => g.push((key, on)),
            _ => groups.push((tick, vec![(key, on)])),
        }
    }

    // Walk the groups, tracking the sounding set
    let mut active: Vec<u8> = Vec::new();
    let mut changes: Vec<(u64, Vec<u8>)> = Vec::new();
    for (tick, g) in &groups {
        for &(key, _) in g.iter().filter(|e| !e.1) {
            if let Some(i) = active.iter().position(|&k| k == key) {
                active.remove(i);
            }
        }
        for &(key, _) in g.iter().filter(|e| e.1) {
            if !active.contains(&key) {
                active.push(key);
            }
        }
        let mut set = active.clone();
        set.sort_unstable();
        if changes.last().map(|c| &c.1) != Some(&set) {
            changes.push((*tick, set));
        }
    }
    let end_tick = groups.last().map(|g| g.0).unwrap_or(0);

    let mut steps: Vec<ChordStep> = Vec::new();
    for (i, (tick, set)) in changes.iter().enumerate() {
        let next = changes.get(i + 1).map(|c| c.0).unwrap_or(end_tick);
        let beats = (next.saturating_sub(*tick)) as f32 / tpb;
        if beats <= 0.0 {
            continue;
        }
        if set.is_empty() {
            // rest: let the previous chord ring on
            if let Some(last) = steps.last_mut() {
                last.beats += beats;
            }
            continue;
        }
        steps.push(chord_step(set, beats));
    }
    if steps.is_empty() {
        return Err("no chords found (only single instants?)".into());
    }
    let bpm = tempo_us.map(|us| 60_000_000.0 / us as f32).unwrap_or(120.0);
    Ok(ParsedMidi { bpm, steps })
}

/// Build a step from a sorted note set (max 6: lowest 5 + highest).
pub fn chord_step(sorted: &[u8], beats: f32) -> ChordStep {
    let mut notes = [0u8; MAX_NOTES];
    let picked: Vec<u8> = if sorted.len() > MAX_NOTES {
        let mut v = sorted[..MAX_NOTES - 1].to_vec();
        v.push(*sorted.last().unwrap_or(&0));
        v
    } else {
        sorted.to_vec()
    };
    for (d, s) in notes.iter_mut().zip(picked.iter()) {
        *d = *s;
    }
    ChordStep { beats, notes, count: picked.len() as u8 }
}

pub fn note_name(n: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", NAMES[(n % 12) as usize], n as i32 / 12 - 1)
}

pub fn chord_names(step: &ChordStep) -> String {
    step.notes[..step.count as usize].iter().map(|&n| note_name(n)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn vlq(mut v: u32, out: &mut Vec<u8>) {
        let mut bytes = vec![(v & 0x7F) as u8];
        v >>= 7;
        while v > 0 {
            bytes.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        bytes.reverse();
        out.extend(bytes);
    }

    /// Minimal format-0 SMF writer for tests: (delta ticks, raw event bytes)
    pub fn smf(tpb: u16, events: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut track = Vec::new();
        for (delta, bytes) in events {
            vlq(*delta, &mut track);
            track.extend(bytes);
        }
        track.extend([0x00, 0xFF, 0x2F, 0x00]); // end of track
        let mut out = b"MThd".to_vec();
        out.extend(6u32.to_be_bytes());
        out.extend(0u16.to_be_bytes());
        out.extend(1u16.to_be_bytes());
        out.extend(tpb.to_be_bytes());
        out.extend(b"MTrk");
        out.extend((track.len() as u32).to_be_bytes());
        out.extend(track);
        out
    }

    fn on(n: u8) -> Vec<u8> {
        vec![0x90, n, 100]
    }
    fn off(n: u8) -> Vec<u8> {
        vec![0x80, n, 0]
    }

    #[test]
    fn extracts_chords_and_beats() {
        // 96 bpm (625000 us), 480 tpb.
        // Chord 1: C4 E4 G4 struck slightly apart (0 / 10 / 20 ticks, < 1/16 beat), 4 beats.
        // Chord 2: F3 A3 C4 for 2 beats, then a 1-beat rest (extends chord 2).
        // Chord 3: 8 notes -> trimmed to 6 (lowest 5 + highest), 2 beats.
        let mut ev: Vec<(u32, Vec<u8>)> = vec![(0, vec![0xFF, 0x51, 0x03, 0x09, 0x89, 0x68])];
        ev.push((0, on(60)));
        ev.push((10, on(64)));
        ev.push((10, on(67)));
        ev.push((1900, off(60)));
        ev.push((0, off(64)));
        ev.push((0, off(67)));
        ev.extend([(0, on(53)), (0, on(57)), (0, on(60))]);
        ev.push((960, off(53)));
        ev.extend([(0, off(57)), (0, off(60))]);
        let big = [36u8, 43, 48, 52, 55, 59, 62, 76];
        for (i, n) in big.iter().enumerate() {
            ev.push((if i == 0 { 480 } else { 0 }, on(*n)));
        }
        for (i, n) in big.iter().enumerate() {
            ev.push((if i == 0 { 960 } else { 0 }, off(*n)));
        }
        let p = parse_smf(&smf(480, &ev)).expect("parse");
        assert!((p.bpm - 96.0).abs() < 0.01, "bpm {}", p.bpm);
        assert_eq!(p.steps.len(), 3, "{:?}", p.steps);
        assert_eq!(chord_names(&p.steps[0]), "C4 E4 G4");
        assert!((p.steps[0].beats - 4.0).abs() < 0.05, "beats {}", p.steps[0].beats);
        assert_eq!(chord_names(&p.steps[1]), "F3 A3 C4");
        assert!((p.steps[1].beats - 3.0).abs() < 0.01, "rest not merged: {}", p.steps[1].beats);
        assert_eq!(p.steps[2].count, 6);
        assert_eq!(&p.steps[2].notes, &[36, 43, 48, 52, 55, 76]);
        assert!((p.steps[2].beats - 2.0).abs() < 0.01);
    }

    #[test]
    fn rejects_empty_and_garbage() {
        assert!(parse_smf(b"not a midi file").is_err());
        assert!(parse_smf(&smf(480, &[(0, vec![0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20])])).is_err());
    }
}
