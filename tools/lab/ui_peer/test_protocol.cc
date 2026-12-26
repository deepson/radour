// SPDX-License-Identifier: GPL-3.0-or-later
#include "protocol.h"
#include <limits>

using namespace eq;

int main () try {
	int fd[2];
	check (!socketpair (AF_UNIX, SOCK_SEQPACKET, 0, fd), "socketpair");
	constexpr auto header = offsetof (Message, data);
	auto reject = [&] (const Message& frame, size_t length = offsetof (Message, data)) {
		check (send (fd[0], &frame, length, MSG_NOSIGNAL) == static_cast<ssize_t> (length), "send");
		try {
			Message::receive (fd[1], 100);
		} catch (const std::runtime_error&) {
			return;
		}
		throw std::runtime_error ("malformed message accepted");
	};
	reject ({Op::value}, header - 1);
	reject ({Op::value, 64});
	reject ({Op::value, gain, std::numeric_limits<float>::quiet_NaN ()});
	reject ({static_cast<Op> (99)});
	reject ({Op::atom});
	Message msg {Op::value};
	msg.size = 8;
	reject (msg, header + 8);
	msg.size = sizeof msg.data + 1;
	check (!msg.send_to (fd[0]), "overflow");
	msg = {Op::value, gain, 3.2f};
	check (msg.send_to (fd[0]), "send value");
	auto value = Message::receive (fd[1], 100);
	check (value.op == msg.op && value.port == gain && value.value == msg.value, "value");
	close (fd[0]);
	try {
		Message::receive (fd[1], 100);
	} catch (const Disconnected&) {
		close (fd[1]);
		return 0;
	}
	throw std::runtime_error ("missing disconnect");
} catch (const std::exception& e) {
	std::cerr << e.what () << std::endl;
	return 1;
}
