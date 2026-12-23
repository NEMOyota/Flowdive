//! Memory-backed mono PCM shared by the in-process recognizer and fixtures.
#[cfg(test)]
use windows::{Win32::UI::Shell::SHCreateMemStream, core::HSTRING};
use windows::{
    Win32::{
        Media::{Audio::WAVEFORMATEX, Speech::*},
        System::Com::*,
    },
    core::GUID,
};

#[link(name = "sapi", kind = "static")]
unsafe extern "system" {
    static SPDFID_WaveFormatEx: GUID;
}

pub fn stream(memory: &IStream) -> windows::core::Result<ISpStream> {
    let fmt = WAVEFORMATEX {
        wFormatTag: 1,
        nChannels: 1,
        nSamplesPerSec: 16000,
        nAvgBytesPerSec: 32000,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    unsafe {
        let stream: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_INPROC_SERVER)?;
        stream.SetBaseStream(memory, &raw const SPDFID_WaveFormatEx, &fmt)?;
        Ok(stream)
    }
}

#[cfg(test)]
// The synthesizer is test-only and explicitly bound to a memory stream.
// It cannot fall back to the system's speaker.
pub(crate) fn synthetic(phrase: &str) -> Vec<i16> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let result = {
            let memory = SHCreateMemStream(None).unwrap();
            let wave = stream(&memory).unwrap();
            let voice: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_INPROC_SERVER).unwrap();
            voice.SetOutput(&wave, false).unwrap();
            voice
                .Speak(&HSTRING::from(phrase), SPF_IS_NOT_XML.0 as u32, None)
                .unwrap();
            let mut stat = STATSTG::default();
            memory.Stat(&mut stat, STATFLAG_NONAME).unwrap();
            assert!((10000..320000).contains(&stat.cbSize));
            memory.Seek(0, STREAM_SEEK_SET, None).unwrap();
            let mut bytes = vec![0u8; stat.cbSize as usize];
            let mut len = 0u32;
            memory
                .Read(
                    bytes.as_mut_ptr().cast(),
                    bytes.len() as u32,
                    Some(&mut len),
                )
                .ok()
                .unwrap();
            assert_eq!(len as usize, bytes.len());
            let mut pcm = vec![0i16; 3200];
            pcm.extend(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| i16::from_le_bytes(*pair)),
            );
            pcm.extend([0; 12000]);
            pcm
        };
        CoUninitialize();
        result
    }
}
