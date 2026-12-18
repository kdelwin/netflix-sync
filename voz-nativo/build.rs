// Pone el ícono y los datos de la app en el .exe de Windows.
fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Voz");
        res.set("FileDescription", "Voz - llamadas de voz");
        res.set("CompanyName", "Kevin Elwin");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no se pudo poner el ícono: {e}");
        }
    }
}
