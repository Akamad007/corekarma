use anyhow::{Result, ensure};
use flacenc::{component::BitRepr, error::Verify};
/// Check the same bounded PCM WAV format accepted by the encoder.
pub fn validate_wav(wav: &[u8]) -> Result<()> {
    wav_parts(wav).map(|_| ())
}

fn wav_parts(w: &[u8]) -> Result<(u16, u32, &[u8])> {
    ensure!(
        (44..=compute_protocol::domain::MAX_BLOB).contains(&w.len()),
        "Choose a PCM WAV file no larger than 8 MiB."
    );
    let u16at = |i: usize| u16::from_le_bytes([w[i], w[i + 1]]);
    let u32at = |i: usize| u32::from_le_bytes([w[i], w[i + 1], w[i + 2], w[i + 3]]);
    ensure!(
        &w[..4] == b"RIFF"
            && u32at(4) as usize == w.len() - 8
            && &w[8..16] == b"WAVEfmt "
            && u32at(16) == 16
            && u16at(20) == 1
            && &w[36..40] == b"data"
            && u32at(40) as usize == w.len() - 44,
        "Export a standard RIFF WAV with a PCM format header and a single data chunk, without metadata or extra chunks."
    );
    let ch = u16at(22);
    let rate = u32at(24);
    ensure!(
        matches!(ch, 1 | 2)
            && (8000..=48000).contains(&rate)
            && u16at(34) == 16
            && u16at(32) == ch * 2
            && u32at(28) == rate * u32::from(ch) * 2,
        "Export as 16-bit PCM WAV, with one or two channels and a sample rate from 8 to 48 kHz."
    );
    let bytes = &w[44..];
    ensure!(
        !bytes.is_empty()
            && bytes.len().is_multiple_of(ch as usize * 2)
            && bytes.len() <= rate as usize * ch as usize * 2 * 120,
        "Choose a WAV with complete audio frames and a duration greater than zero and at most two minutes."
    );
    Ok((ch, rate, bytes))
}

/// Encode canonical PCM WAV only. No playlists, attachments, tags or embedded scripts.
pub fn flac(w: &[u8], profile: u8) -> Result<Vec<u8>> {
    ensure!(profile <= 8, "FLAC profile must be between 0 and 8.");
    let (ch, rate, bytes) = wav_parts(w)?;
    let samples = bytes
        .chunks_exact(2)
        .map(|b| i32::from(i16::from_le_bytes([b[0], b[1]])))
        .collect::<Vec<_>>();
    let mut settings = flacenc::config::Encoder::default();
    settings.block_size = 512 + usize::from(profile) * 448;
    settings.multithread = false;
    let config = settings
        .into_verified()
        .map_err(|_| anyhow::anyhow!("codec settings rejected"))?;
    let source = flacenc::source::MemSource::from_samples(&samples, ch as usize, 16, rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|_| anyhow::anyhow!("PCM encoding failed"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|_| anyhow::anyhow!("FLAC output failed"))?;
    Ok(sink.as_slice().to_vec())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoded_flac_matches_all_pcm_samples() {
        let wav = include_bytes!("../../../examples/tone.wav");
        let data = flac(wav, 5).unwrap();
        let mut decoder = claxon::FlacReader::new(data.as_slice()).unwrap();
        let actual = decoder.samples().collect::<Result<Vec<_>, _>>().unwrap();
        let expected = wav[44..]
            .chunks_exact(2)
            .map(|s| i32::from(i16::from_le_bytes([s[0], s[1]])))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }
    #[test]
    fn pcm_profile() {
        let wav = include_bytes!("../../../examples/tone.wav");
        for level in 0..=8 {
            assert!(flac(wav, level).unwrap().starts_with(b"fLaC"))
        }
        let mut bad = wav.to_vec();
        bad[36] = 0;
        assert!(flac(&bad, 5).is_err());
        assert!(flac(&[], 5).is_err());
    }

    #[test]
    fn preflight_uses_the_encoders_exact_wav_rules() {
        let wav = include_bytes!("../../../examples/tone.wav");
        assert!(validate_wav(wav).is_ok());
        for (offset, message) in [(36, "single data chunk"), (34, "16-bit PCM")] {
            let mut unsupported = wav.to_vec();
            unsupported[offset] = 0;
            assert!(
                validate_wav(&unsupported)
                    .unwrap_err()
                    .to_string()
                    .contains(message)
            );
            assert_eq!(
                validate_wav(&unsupported).unwrap_err().to_string(),
                flac(&unsupported, 5).unwrap_err().to_string()
            );
        }
    }
}
