//! 纯声明式插件：不导出任何函数。
//! 「文本翻译」标签由 plugin.json 的 contributes.panels（attachTo: "translate"）
//! 挂载到翻译面板；表单 behavior: "translate" 由宿主走翻译管线执行。