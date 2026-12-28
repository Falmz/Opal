//! Run the same stream evaluator used by Opal.exe --typing-check.
fn main() -> std::io::Result<()> {
    smooth_core::typing_check::run(std::io::stdin().lock(), std::io::stdout().lock())
}
