import CRAWmakaseFFI
import XCTest

final class AbiLayoutTests: XCTestCase {
    func testFfiStructSizesAlignmentsAndOffsetsMatchRust() {
        var info = RmAbiLayoutInfo()
        rm_abi_layout_info(&info)

        XCTAssertEqual(info.abi_version, RM_ABI_VERSION)

        XCTAssertEqual(Int(info.host_state_size), MemoryLayout<RmHostState>.size)
        XCTAssertEqual(Int(info.host_state_align), MemoryLayout<RmHostState>.alignment)
        XCTAssertEqual(Int(info.host_state_off_visible), MemoryLayout<RmHostState>.offset(of: \.visible))
        XCTAssertEqual(
            Int(info.host_state_off_display_hdr_current),
            MemoryLayout<RmHostState>.offset(of: \.display_hdr_current)
        )

        XCTAssertEqual(Int(info.tick_outcome_size), MemoryLayout<RmTickOutcome>.size)
        XCTAssertEqual(Int(info.tick_outcome_align), MemoryLayout<RmTickOutcome>.alignment)
        XCTAssertEqual(
            Int(info.tick_outcome_off_quit_decision),
            MemoryLayout<RmTickOutcome>.offset(of: \.quit_decision)
        )
        XCTAssertEqual(
            Int(info.tick_outcome_off_next_deadline_ns),
            MemoryLayout<RmTickOutcome>.offset(of: \.next_deadline_ns)
        )

        XCTAssertEqual(Int(info.bytes_size), MemoryLayout<RmBytes>.size)
        XCTAssertEqual(Int(info.bytes_align), MemoryLayout<RmBytes>.alignment)

        XCTAssertEqual(Int(info.image_buffer_size), MemoryLayout<RmImageBuffer>.size)
        XCTAssertEqual(Int(info.image_buffer_align), MemoryLayout<RmImageBuffer>.alignment)
        XCTAssertEqual(
            Int(info.image_buffer_off_generation),
            MemoryLayout<RmImageBuffer>.offset(of: \.generation)
        )
        XCTAssertEqual(
            Int(info.image_buffer_off_owner),
            MemoryLayout<RmImageBuffer>.offset(of: \.owner)
        )

        XCTAssertEqual(Int(info.viewport_config_size), MemoryLayout<RmViewportConfig>.size)
        XCTAssertEqual(Int(info.viewport_config_align), MemoryLayout<RmViewportConfig>.alignment)

        XCTAssertEqual(Int(info.histogram_data_size), MemoryLayout<RmHistogramData>.size)
        XCTAssertEqual(Int(info.histogram_data_align), MemoryLayout<RmHistogramData>.alignment)
        XCTAssertEqual(
            Int(info.histogram_data_off_hdr_bins),
            MemoryLayout<RmHistogramData>.offset(of: \.hdr_bins)
        )
        XCTAssertEqual(
            Int(info.histogram_data_off_revision),
            MemoryLayout<RmHistogramData>.offset(of: \.revision)
        )
    }
}
