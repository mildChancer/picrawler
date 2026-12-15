use picrawler::{gait, kinematics, cell::LegCell, py::{Int, Float, Num}};
fn show(x: Num) -> String { match x { Num::Int(i) => format!("{}", i), Num::Float(f) => format!("{:?}", f) } }
fn main() {
    let d = gait::derived();
    for v in [d.temp_a, d.temp_b, d.temp_c, d.temp_alpha, d.turn_x1, d.turn_y1, d.turn_x0, d.turn_y0] { print!("{} ", show(v)); }
    println!();
    let mut ct: Vec<LegCell> = vec![];
    for c in [[Int(60), Int(0), Int(-30)], [Int(45), Int(45), Int(-50)], [Float(0.0), Float(0.0), Float(0.0)], [Int(300), Int(-20), Float(1.5)]] {
        let r = kinematics::coord2polar(c, &mut ct).unwrap();
        println!("{} {} {}", show(r[0]), show(r[1]), show(r[2]));
        let p = kinematics::polar2coord([r[1], r[0], r[2]]).unwrap();
        println!("  {} {} {}", show(p[0]), show(p[1]), show(p[2]));
    }
    let mut ml = gait::MoveList::new();
    let li = ml.turn_angle_coord(Int(30)).unwrap();
    println!("{}", li.iter().map(|&x| show(x)).collect::<Vec<_>>().join(" "));
    println!("dance {}", ml.dance().unwrap().len());
}
