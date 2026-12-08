//! Curated Piper downloads. ONNX hashes come from upstream LFS; config hashes are of raw files.
use std::path::{Path, PathBuf};

pub(crate) struct PiperVoice {
    pub id: &'static str,
    pub label: &'static str,
    pub source: &'static str,
    pub onnx: (u64, &'static str),
    pub config: (u64, &'static str),
}

impl PiperVoice {
    pub fn model(&self, home: &Path) -> PathBuf {
        let basename = self.source.rsplit('/').next().expect("Piper model name");
        crate::config::paths::piper_models_dir(home).join(format!("{basename}.onnx"))
    }
}

pub(crate) static PIPER_VOICES: [PiperVoice; 5] = [
    PiperVoice {
        id: "piper:jarvis",
        label: "Jarvis",
        source: "jgkawell/jarvis/resolve/37f8763122312665f091d1fc760abaf1f79b02cc/en/en_GB/jarvis/medium/jarvis-medium",
        onnx: (
            63_511_038,
            "3f6534bd4050931b4c7d16ef777bafa2d90eb1e7baa8af9358623ffe609506da",
        ),
        config: (
            7266,
            "f2c2d77f64ed6e771fc7d2defa59cd47d6bd03c3e7602c732d63ea46954f2553",
        ),
    },
    PiperVoice {
        id: "piper:hfc-male",
        label: "Hfc Male",
        source: "rhasspy/piper-voices/resolve/b9110752e0ab85cfcf6fc4606b9a08df4c5c1c25/en/en_US/hfc_male/medium/en_US-hfc_male-medium",
        onnx: (
            63_221_984,
            "e5c439ef26fa3a230a307f5dd96521ccfb9de16ea3796016920e6c7a624ef542",
        ),
        config: (
            6383,
            "1212ae4c83758e9479a63f71b6e408827990f643e0febcc11d408c664c66ffad",
        ),
    },
    PiperVoice {
        id: "piper:ryan",
        label: "Ryan",
        source: "rhasspy/piper-voices/resolve/b9110752e0ab85cfcf6fc4606b9a08df4c5c1c25/en/en_US/ryan/medium/en_US-ryan-medium",
        onnx: (
            63_221_984,
            "33b53106e049f68a51f014e4fa10bf5a04e0f7d6668692dc05228cc4554c1d71",
        ),
        config: (
            6382,
            "d29061675e660113d51f81650e922134d94cab750271f9ce2bcb05121f925a60",
        ),
    },
    PiperVoice {
        id: "piper:cori",
        label: "Cori",
        source: "rhasspy/piper-voices/resolve/b9110752e0ab85cfcf6fc4606b9a08df4c5c1c25/en/en_GB/cori/medium/en_GB-cori-medium",
        onnx: (
            63_221_984,
            "2e0a55e140de672aa19b182602b407607bd2e6c35fc6020c0b1516053c02e995",
        ),
        config: (
            6354,
            "7204f5ead17759278419129290e51ebb414f09f7ac6cd0e567532592956bbbac",
        ),
    },
    PiperVoice {
        id: "piper:mei",
        label: "Mei",
        source: "VINUK/piper-gpl-revamped-voices/resolve/1dfd49923c527223c0eec74e37f23a93833bddf0/en/en_US/mei/high_extened/en_US-mei-high",
        onnx: (
            129_090_940,
            "d44b3ae5448f3032f5aee17bb8c187239133e7865161dc0d8f0d8f852d549832",
        ),
        config: (
            5036,
            "b46f3f2b03e91b0d2a623256959b0c79f4e1bdcdf443f19092778a535e0b7d9a",
        ),
    },
];
