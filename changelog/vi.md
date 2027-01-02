# Nhật ký thay đổi

Các thay đổi đáng chú ý, mới nhất ở trên cùng. Quy trình Deploy từ chối phát hành khi mục Unreleased còn trống, và đóng dấu mục đó bằng phiên bản được phát hành.

## Unreleased

## v0.3.0 - 2027-01-02

### Đã thêm

- Thêm tính năng nén nền nhiều đoạn kèm tóm tắt liên tục, trích dẫn quy tắc đang hoạt động, rẽ nhánh phiên đang chạy, rẽ nhánh theo từng tin nhắn, áp dụng lại sau khi hoàn tác và sửa chữa phiên bị hỏng.
- Thêm tính năng đọc tài liệu Hangul (`.hwpx`/`.hwp`) và kết xuất PDF viết thuần Rust, phát hiện hoạt động giọng nói Silero VAD, lịch cron tùy chỉnh cùng các điều khiển kiểm tra và dọn dẹp đĩa và bộ nhớ lưu trữ.
- Thêm 16 bộ chủ đề màu giấy phép MIT, tùy chọn độ rộng hội thoại (`default`, `wide`, `full`), điều khiển phong cách trả lời, công thức toán nội tuyến với một dấu đô la kèm bộ nhớ đệm LRU KaTeX có giới hạn, hướng dẫn làm quen 5 bước với sửa lỗi Doctor một chạm và tài liệu hướng dẫn người dùng tiếng Anh/Hàn.
- Thêm lưu trữ tệp đa tài khoản cho Antigravity `agy acp` có chuyển dự phòng theo hạn mức, hỗ trợ mô hình StepFun và DeepSeek, mức nỗ lực `persistent` của GPT-6.3 và proxy loopback tùy chọn `PAGE_HOST` với truyền phát phương tiện chia đoạn Range `206` cho điện thoại đã ghép đôi.

### Cải thiện

- Tăng tốc ảo hóa bản ghi, kết xuất gia tăng, phát lại terminal không sao chép và khớp regex vòng lặp lười O(1) cho tài liệu lớn, đồng thời thu nhỏ 3 lần bộ nhớ đệm đồ thị mã dùng chung nhờ phân trang theo khóa.
- Chuyển dọn dẹp worktree sang chạy nền kèm lưu trữ và khôi phục công việc chưa commit, thêm bảo vệ tệp gitignored duy nhất và tách các tiến trình do người dùng khởi chạy để tiếp tục hoạt động sau khi khởi động lại ứng dụng.
- Cải thiện chuyển giao bot hai chiều (giới hạn mặc định 10) có phê duyệt toàn văn nội dung gửi đi, đánh thức gộp các lượt phương tiện qua lần khởi động lại và chờ lệnh an toàn khi khởi động lại kèm loại bỏ đọc trùng lặp.

### Đã sửa

- Gia cố quá trình đóng trang, xử lý tiêu điểm và đưa khung nhìn ẩn về trạng thái nghỉ trong trình duyệt tích hợp để việc đóng trang khi tác tử đang chạy không còn làm sập ứng dụng.
- Sửa chuẩn hóa không gian làm việc trên ổ đĩa mạng ánh xạ của Windows, độ an toàn khi dọn bộ nhớ lưu trữ có liên kết tượng trưng, chỉnh sửa lặp lại trên cùng trang OOXML/PDF cùng kiểm tra tiến trình zombie chưa thu gom và tái sử dụng PID trên Linux/macOS.

### Bảo mật

- Tăng cường lớp bảo vệ shell cho `gh` CLI và `git push --force`, ẩn bí mật theo luồng, xác thực chủ sở hữu và điện thoại đã ghép đôi trên proxy loopback `PAGE_HOST` và cô lập cờ trong liên kết sâu `easyhub://`.
- Cập nhật `zbus` (`5.19.3`), `secret-service` (`5.2.0`), `js-yaml` (`4.4.1`), `nodemailer` (`10.6.11`), `ws` (`8.23.4`), `vite` (`7.3.8`) và `electron` (`43.10.1`) để xử lý các khuyến cáo bảo mật.

## v0.2.0 - 2026-12-20

### Đã thêm

- Các nhà cung cấp hình ảnh tùy chỉnh nay hỗ trợ cả tạo và chỉnh sửa hình ảnh, mặc định chặn các điểm cuối HTTP công khai không mã hóa.
- Thêm tính năng điều phối công cụ JavaScript trong hộp cát (`codemode`) để chạy các lệnh gọi công cụ nhiều bước bên trong một worker cô lập.
- Thêm tìm kiếm bản ghi ngay trong khung xem (`Ctrl+F`) ở giao diện terminal, cùng với hiển thị sơ đồ Unicode, ảnh nội tuyến trong terminal, siêu liên kết có thể nhấp và khôi phục phiên terminal.
- Thêm điểm kiểm tra tạm dừng và tiếp tục phiên theo phạm vi, tóm tắt tùy chọn khi tua lại nhánh bị bỏ và nhắc tiến độ tùy chọn trong các lượt chạy im lặng kéo dài.
- Thêm bảng thông báo nổi kèm âm báo cho bản macOS chưa ký, cùng hỗ trợ trình cập nhật arm64 có xác minh SHA-512.
- Cập nhật nhận diện thương hiệu EasyHub trên ứng dụng máy tính, trang web và biểu tượng sang logo dải ruy-băng EH mới.

### Cải thiện

- Gợi ý tin nhắn tiếp theo nay hủy ngay khi bạn bắt đầu gõ, áp dụng giới hạn thời gian và chạy ở mức nỗ lực thấp hơn.
- Mở rộng ảnh chụp lượt chạy sang thư mục thường và khôi phục có nhận diện xung đột, đồng thời giữ lại đầu ra terminal sau khi tiến trình nền kết thúc.
- Cải thiện bộ nhớ đệm prompt khi chờ công cụ và phê duyệt, tìm kiếm từ khóa cho công cụ trì hoãn và tự động nối lại các luồng MCP bị gián đoạn.
- Tăng tốc tải lịch sử phiên, tua lại, dọn dẹp, lưu phòng, thống kê mức sử dụng, sắp xếp tệp không gian làm việc, mã hóa video từ xa và kết xuất hình ảnh cùng PDF.

### Đã sửa

- Cải thiện khả năng phát hiện phản hồi bị treo, dừng im lặng không có đầu ra, vượt giới hạn ngữ cảnh và lỗi cổng lồng nhau giữa các nhà cung cấp.
- Sửa tính năng nhập hồ sơ trình duyệt có theo dõi thư mục Tải xuống, hiển thị lỗi cài đặt mô hình effort judge trong trạng thái và nhật ký, và hiển thị quy tắc đặt tên webhook ngay trong biểu mẫu.
- Sửa giới hạn mức nỗ lực và xung đột hủy của câu hỏi phụ chạy nền, cùng xử lý đầu vào terminal khi phản hồi đến trễ.
- Khôi phục chữ ký trình cài đặt Windows và sửa kiểm tra trạng thái Git worktree trên các ngôn ngữ không phải tiếng Anh.

### Bảo mật

- Mở rộng kiểm tra độ tin cậy dự án sang prompt hook và tệp hướng dẫn dự án trước khi chạy hoặc tải chúng.
- Tăng cường kết nối MCP OAuth bằng xác minh đơn vị phát hành, đồng thời siết chặt cô lập hộp cát, cấu hình SSH mặc định và xác thực phiên terminal chạy nền.

## v0.1.0 - 2026-12-04

- Mật khẩu Chrome giờ được nhập trong một luồng có hướng dẫn: EasyHub đọc trực tiếp phần đọc được (Windows, macOS), rồi mở trang xuất của Chrome, tìm tệp CSV đã xuất trong Tải xuống, nhập và xóa nó. Hỗ trợ cả tệp xuất của Firefox, Bitwarden, 1Password và LastPass. Mật khẩu khác với mật khẩu đã lưu sẽ chờ bạn chọn, và có thể hoàn tác lần nhập. Đã bỏ tính năng nhập cookie.

Bản phát hành đầu tiên của EasyHub. Nguồn gốc và ghi công giấy phép có trong `NOTICE.md`.
