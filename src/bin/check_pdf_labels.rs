/// Dumps PageLabels from a PDF to verify they're written correctly.
/// Run: cargo run --bin check_pdf_labels -- path/to/file.pdf
use lopdf::Document;

fn main() {
    let path = std::env::args().nth(1).expect("Usage: check_pdf_labels <file.pdf>");
    let doc = Document::load(&path).expect("failed to load PDF");

    let catalog_id = doc.trailer.get(b"Root")
        .expect("no Root in trailer")
        .as_reference()
        .expect("Root is not a reference");

    let catalog = doc.get_object(catalog_id)
        .expect("catalog not found")
        .as_dict()
        .expect("catalog not a dict");

    println!("Catalog keys: {:?}", catalog.iter().map(|(k,_)| String::from_utf8_lossy(k).to_string()).collect::<Vec<_>>());

    match catalog.get(b"PageLabels") {
        Ok(pl) => println!("PageLabels: {:?}", pl),
        Err(_) => println!("NO PageLabels entry in catalog!"),
    }
}
