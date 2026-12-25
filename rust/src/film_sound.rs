//! The sound of a film that is taken picture by picture. No device plays along then: every frame mixes as much sound as its
//! picture is seen, so what is heard belongs to it however long the picture took. What the pictures of the film show goes into
//! a WAV file, from the first of them to the last.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use horizon_audio::{AudioMixer, clamp_output};

/// Bytes before the first sample.
const HEAD: u32 = 44;
const SIDES: u32 = 2;
/// Bytes of a moment on both sides.
const MOMENT: u32 = SIDES * size_of::<f32>() as u32;

pub(crate) struct FilmSound {
    path: PathBuf,
    /// Seconds of all frames so far, and the moments that were mixed for them. A frame isn't always a whole number of moments.
    passed: f64,
    mixed: u64,
    levels: Vec<f32>,
    file: Option<Tape>,
    is_over: bool,
}

struct Tape {
    file: BufWriter<File>,
    moments: u64,
}

impl FilmSound {
    pub fn new(path: PathBuf) -> Self {
        Self { path, passed: 0.0, mixed: 0, levels: Vec::new(), file: None, is_over: false }
    }

    /// Mixes the sound of a frame that lasts `seconds`. It is kept if its picture belongs to the film.
    pub fn frame(&mut self, mixer: &AudioMixer, seconds: f64, is_seen: bool) {
        self.passed += seconds;
        let rate = mixer.sample_rate();
        let until = (self.passed * f64::from(rate)).round() as u64;
        let moments = until.saturating_sub(self.mixed);
        self.mixed = until;
        // Also before the film, because the sounds have to be where they would be when it begins.
        self.levels.resize(moments as usize * SIDES as usize, 0.0);
        mixer.mix(&mut self.levels);
        if self.is_over {
            return;
        }
        if !is_seen {
            if self.file.is_some() {
                self.end();
            }
            return;
        }
        clamp_output(&mut self.levels);
        if let Err(why) = self.keep(rate) {
            crate::core::log_warning!("The sound of the film can't be written to {}: {why}.", self.path.display());
            (self.file, self.is_over) = (None, true);
        }
    }

    fn keep(&mut self, rate: u32) -> io::Result<()> {
        let tape = match &mut self.file {
            Some(tape) => tape,
            none => none.insert(Tape::new(&self.path, rate)?),
        };
        tape.moments += self.levels.len() as u64 / u64::from(SIDES);
        self.levels.iter().try_for_each(|level| tape.file.write_all(&level.to_le_bytes()))
    }

    /// The film is over. What was kept becomes a file that can be played.
    pub fn end(&mut self) {
        self.is_over = true;
        let Some(tape) = self.file.take() else { return };
        match tape.close() {
            Ok(()) => crate::core::log_info!("The sound of the film is in {}.", self.path.display()),
            Err(why) => crate::core::log_warning!("The sound of the film can't be written to {}: {why}.", self.path.display()),
        }
    }
}

impl Drop for FilmSound {
    fn drop(&mut self) {
        self.end();
    }
}

impl Tape {
    fn new(path: &Path, rate: u32) -> io::Result<Self> {
        if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)?;
        }
        let mut file = BufWriter::new(File::create(path)?);
        // How long it gets is written at the end, see `close`.
        let mut head = Vec::with_capacity(HEAD as usize);
        head.extend(b"RIFF\0\0\0\0WAVEfmt ");
        head.extend(16_u32.to_le_bytes());
        // 3 is for numbers with a point.
        head.extend(3_u16.to_le_bytes());
        head.extend((SIDES as u16).to_le_bytes());
        head.extend(rate.to_le_bytes());
        head.extend((rate * MOMENT).to_le_bytes());
        head.extend((MOMENT as u16).to_le_bytes());
        head.extend(32_u16.to_le_bytes());
        head.extend(b"data\0\0\0\0");
        file.write_all(&head)?;
        Ok(Self { file, moments: 0 })
    }

    fn close(mut self) -> io::Result<()> {
        let bytes = u32::try_from(self.moments * u64::from(MOMENT)).unwrap_or(u32::MAX - HEAD);
        self.file.seek(SeekFrom::Start(4))?;
        self.file.write_all(&(bytes + HEAD - 8).to_le_bytes())?;
        self.file.seek(SeekFrom::Start(u64::from(HEAD) - 4))?;
        self.file.write_all(&bytes.to_le_bytes())?;
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use horizon_audio::{PlayOptions, Sound, decode_wav};

    use super::*;

    #[test]
    fn a_film_has_as_much_sound_as_its_pictures_last() {
        let mixer = AudioMixer::new(44_100);
        // Goes up from silence, so each moment tells how far the sound is.
        let ramp: Vec<f32> = (0..88_200).flat_map(|at| [at as f32 / 400_000.0; 2]).collect();
        let sound = Sound::from_levels(&ramp, 44_100, "ramp").unwrap();
        mixer.play_with(Some(&sound), PlayOptions::default());
        let folder = std::env::temp_dir().join(format!("horizon-film-{}", std::process::id()));
        let path = folder.join("storm.wav");
        let mut film = FilmSound::new(path.clone());
        // 60 pictures of a second that isn't a whole number of moments for each, after 7 frames that nobody sees.
        for frame in 0..80 {
            film.frame(&mixer, 1.0 / 60.0, (7..67).contains(&frame));
        }
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(bytes.len(), HEAD as usize + 44_100 * MOMENT as usize);
        let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert_eq!((number(4), number(24), number(40)), (bytes.len() as u32 - 8, 44_100, bytes.len() as u32 - HEAD));
        let read = decode_wav(&bytes, "storm").unwrap();
        assert!((read.duration() - 1.0).abs() < 1.0e-4, "{}", read.duration());
        // It begins where the sound was when the first picture was seen, and goes on without a gap.
        let level = |moment: usize| f32::from_le_bytes(bytes[HEAD as usize + moment * MOMENT as usize..][..4].try_into().unwrap());
        let step = (level(40_000) - level(4_000)) / 36_000.0;
        assert!(level(0) > 0.0 && step > 0.0);
        let far = (level(0) / step).round();
        assert!((far - 7.0 * 735.0).abs() < 60.0, "it begins {far} moments into the sound");
        for moment in 1_000..44_000 {
            let gap = level(moment + 1) - level(moment);
            // A sound has 65,536 levels.
            assert!(gap.abs() < 4.0e-5, "a jump of {gap} at {moment}");
        }
    }
}
