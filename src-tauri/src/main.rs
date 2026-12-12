// 阻止 Windows 下出现多余的控制台窗口
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    switcher_lib::run()
}
