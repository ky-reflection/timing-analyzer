use std::process::Command;

use serde_json::Value;

#[test]
fn analyzes_the_bundled_metronome_from_another_directory() {
    let audio = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/metronome.wav");
    for options in [&[][..], &["--auto-range"][..]] {
        let output = Command::new(env!("CARGO_BIN_EXE_timing-analyzer"))
            .current_dir(std::env::temp_dir())
            .arg(audio)
            .args(options)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let timing: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(timing["mode"], "constant");
        let tempo = timing["tempo"].as_array().unwrap();
        assert_eq!(tempo.len(), 1);
        assert!((tempo[0]["bpm"].as_f64().unwrap() - 140.0).abs() < 0.05);
        assert!((timing["offset"].as_f64().unwrap() - 0.137).abs() < 0.025);
    }
}
