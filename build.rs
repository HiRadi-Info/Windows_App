fn main() {
	println!("cargo:rerun-if-changed=app.ico");
	println!("cargo:rerun-if-changed=app.manifest");

	if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
		return;
	}

	let mut resource = winresource::WindowsResource::new();
	resource.set_icon("app.ico");
	resource.set_manifest_file("app.manifest");
	resource.set("ProductName", "ハイウェイラジオ 情報まとめ");
	resource.set("FileDescription", "ハイウェイラジオ 情報まとめ");
	resource.set("OriginalFilename", "1620kHz-Windows-App.exe");
	resource.set("LegalCopyright", "MIT License");
	resource.set_language(0x0411);

	if let Err(error) = resource.compile() {
		panic!("Windows リソースのコンパイルに失敗しました: {error}");
	}
}
