fn main() -> std::io::Result<()> {
    // `ratatui::run` enables raw mode and the alternate screen, and installs a
    // panic hook that restores the terminal before the panic message is printed.
    ratatui::run(lazy_opus::app::run)
}
