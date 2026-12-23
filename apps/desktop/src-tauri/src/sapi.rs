//! On-device Windows recognition of a completed 16 kHz utterance. No input
//! device, speech output, audio file or cloud endpoint is opened by this code.
use flow_core::automation::Result;
use std::time::{Duration, Instant};
use windows::{
    Win32::{Media::Speech::*, System::Com::*, UI::Shell::SHCreateMemStream},
    core::{HSTRING, IUnknown, Interface, PCWSTR, PWSTR, w},
};
use zeroize::Zeroizing;
const ENGINE: &str = "本机语音识别不可用，请检查 Windows 语音语言包或用文字输入";
const UNCLEAR: &str = "未听清完整指令，请重试或用文字输入";
const TIMED_OUT: &str = "本机语音识别超时，请重试";
fn text(result: &ISpRecoResult) -> Result<String> {
    unsafe {
        let mut raw = PWSTR::null();
        result
            .GetText(0, SPPR_ALL_ELEMENTS.0 as u32, true, &mut raw, None)
            .map_err(|_| UNCLEAR)?;
        if raw.is_null() {
            return Err(UNCLEAR);
        }
        let s = raw.to_string();
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        s.map_err(|_| UNCLEAR)
    }
}

// Bias the recognizer's vocabulary, never autocorrect a transcript or turn a
// near match into permission. Keep free dictation for names and literal text.
fn commands(context: &ISpRecoContext) -> windows::core::Result<ISpRecoGrammar> {
    unsafe {
        let grammar = context.CreateGrammar(2)?;
        grammar.ResetGrammar(0x0804)?;
        let mut state = SPSTATEHANDLE::default();
        grammar.GetRule(
            w!("Flowdive"),
            1,
            (SPRAF_TopLevel.0 | SPRAF_Dynamic.0) as u32,
            true,
            &mut state,
        )?;
        for phrase in [
            "新建标签页",
            "打开新标签页",
            "点击蓝色按钮",
            "向上滚动",
            "向下滚动",
            "暂停",
            "停止",
            "不要点击",
            "别动",
            "我来",
            "取消",
            "不要新建标签页",
            "不要点击蓝色按钮",
        ] {
            grammar.AddWordTransition(
                state,
                SPSTATEHANDLE::default(),
                &HSTRING::from(phrase),
                w!(" "),
                SPWT_LEXICAL,
                1.0,
                std::ptr::null(),
            )?;
        }
        grammar.Commit(0)?;
        grammar.SetRuleIdState(1, SPRS_ACTIVE)?;
        Ok(grammar)
    }
}

fn recognize(pcm: &[i16]) -> Result<String> {
    if pcm.is_empty() || pcm.len() > flow_core::audio::MAX_SAMPLES {
        return Err(UNCLEAR);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(pcm.len() * 2 + 16000));
    for sample in pcm {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    // Let the engine finish decoding the final syllable before end-of-stream.
    bytes.resize(pcm.len() * 2 + 16000, 0);
    unsafe {
        let memory = SHCreateMemStream(Some(&bytes)).ok_or(ENGINE)?;
        let audio = crate::pcm::stream(&memory).map_err(|_| ENGINE)?;
        let engine: ISpRecognizer =
            CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| ENGINE)?;
        engine.SetRecoState(SPRST_INACTIVE).map_err(|_| ENGINE)?;
        engine.SetInput(&audio, false).map_err(|_| ENGINE)?;
        let context = engine.CreateRecoContext().map_err(|_| ENGINE)?;
        context.SetNotifyWin32Event().map_err(|_| ENGINE)?;
        let mask = [
            SPEI_RESERVED1,
            SPEI_RESERVED2,
            SPEI_RECOGNITION,
            SPEI_FALSE_RECOGNITION,
            SPEI_END_SR_STREAM,
        ]
        .iter()
        .fold(0u64, |bits, event| bits | (1u64 << event.0));
        context.SetInterest(mask, mask).map_err(|_| ENGINE)?;
        let grammar = context.CreateGrammar(1).map_err(|_| ENGINE)?;
        grammar
            .LoadDictation(PCWSTR::null(), SPLO_STATIC)
            .map_err(|_| ENGINE)?;
        grammar.SetDictationState(SPRS_ACTIVE).map_err(|_| ENGINE)?;
        let _commands = commands(&context).ok();
        engine.SetRecoState(SPRST_ACTIVE).map_err(|_| ENGINE)?;
        let start = Instant::now();
        let mut transcript = String::new();
        loop {
            if start.elapsed() > Duration::from_secs(10) {
                return Err(TIMED_OUT);
            }
            context.WaitForNotifyEvent(120).map_err(|_| ENGINE)?;
            loop {
                let (mut event, mut count) = (SPEVENT::default(), 0);
                context
                    .GetEvents(1, &mut event, &mut count)
                    .map_err(|_| ENGINE)?;
                if count == 0 {
                    break;
                }
                let kind = SPEVENTENUM(event._bitfield & 0xffff);
                let param_type = SPEVENTLPARAMTYPE((event._bitfield >> 16) & 0xffff);
                if kind == SPEI_END_SR_STREAM {
                    if event.lParam.0 < 0
                        || transcript.trim().is_empty()
                        || transcript.len() > 4096
                        || transcript.chars().any(char::is_control)
                    {
                        return Err(UNCLEAR);
                    }
                    return Ok(transcript.trim().into());
                }
                // GetEvents transfers the reference in lParam. Adopt it once
                // even for a rejected/partial recognition, then release on drop.
                if param_type != SPET_LPARAM_IS_OBJECT || event.lParam.0 == 0 {
                    return Err(UNCLEAR);
                }
                let object = IUnknown::from_raw(event.lParam.0 as _);
                if kind != SPEI_RECOGNITION {
                    return Err(UNCLEAR);
                }
                let result = object.cast::<ISpRecoResult>().map_err(|_| UNCLEAR)?;
                let segment = text(&result)?;
                if segment.trim().is_empty() || !transcript.is_empty() {
                    // Don't join separate phrases into an unintended command.
                    return Err(UNCLEAR);
                }
                transcript = segment;
            }
        }
    }
}

pub async fn transcribe(pcm: Vec<i16>) -> Result<String> {
    static ENGINE_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let pcm = Zeroizing::new(pcm);
    let slot = ENGINE_SLOT
        .try_acquire()
        .map_err(|_| "本机识别忙，请稍后再说")?;
    let task = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|_| ENGINE)?;
            let result = recognize(&pcm);
            CoUninitialize();
            result
        }
    });
    tokio::time::timeout(Duration::from_secs(13), task)
        .await
        .map_err(|_| TIMED_OUT)?
        .map_err(|_| ENGINE)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_buffer_is_rejected_without_a_device() {
        assert_eq!(recognize(&[]), Err(UNCLEAR));
        assert_eq!(recognize(&vec![0; 320001]), Err(UNCLEAR));
    }
    #[tokio::test]
    #[ignore = "requires installed Chinese Windows SAPI dictation and synthetic voices"]
    async fn memory_only_chinese_recognition() {
        use flow_core::audio::{Edge, Vad};
        for phrase in [
            "新建标签页",
            "点击蓝色按钮",
            "向下滚动",
            "向上滚动",
            "不要点击蓝色按钮",
            "停止",
        ] {
            let mut vad = Vad::default();
            let mut utterances = Vec::new();
            // Feed the same conversion used for a 48 kHz stereo device.
            let source = crate::pcm::synthetic(phrase);
            let stereo = source.iter().flat_map(|&s| [s; 6]).collect::<Vec<_>>();
            let mut mic = crate::speech::mic::Frames::new(48_000, 2).unwrap();
            for part in stereo.chunks(514) {
                assert!(mic.push(part, |block| {
                    if let Edge::End(pcm) = vad.feed(&block) {
                        utterances.push(pcm);
                    }
                    true
                }));
            }
            assert_eq!(utterances.len(), 1);
            let result = transcribe(utterances.pop().unwrap()).await.unwrap();
            assert_eq!(result, phrase);
            assert_eq!(
                flow_core::local::parse(&result).is_ok(),
                !matches!(phrase, "停止" | "不要点击蓝色按钮")
            );
        }
        assert_eq!(transcribe(vec![0; 16000]).await, Err(UNCLEAR));
    }
}
