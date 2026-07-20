use aud::semantics::assignment_for_index;

fn main() {
    match assignment_for_index(5) {
        Ok(bits) => println!("Success for index 5: {bits:?}"),
        Err(err) => eprintln!("Error for index 5: {err}"),
    }

    match assignment_for_index(25) {
        Ok(bits) => println!("Success for index 25: {bits:?}"),
        Err(err) => eprintln!("Error for index 25: {err}"),
    }
}
