// Independent check of sample_library --preview 41237 for the documented
// synthetic 24-bit stereo sources. Build separately, never linked to the DAW.
#include <sndfile.h>
#include <algorithm>
#include <cmath>
#include <iostream>
#include <memory>
#include <vector>

int main (int argc, char** argv)
{
    if (argc != 3) {
        std::cerr << "usage: reference source preview.wav\n";
        return 2;
    }
    SF_INFO a {}, b {};
    using File = std::unique_ptr<SNDFILE, decltype (&sf_close)>;
    File input (sf_open (argv[1], SFM_READ, &a), sf_close);
    File output (sf_open (argv[2], SFM_READ, &b), sf_close);
    constexpr sf_count_t offset = 41237;
    constexpr int frames = 48000;
    if (!input || !output || a.samplerate != frames || b.samplerate != frames ||
        a.channels != 2 || b.channels != 2 || b.frames != frames ||
        (a.format & SF_FORMAT_SUBMASK) != SF_FORMAT_PCM_24 ||
        (b.format & SF_FORMAT_SUBMASK) != SF_FORMAT_FLOAT ||
        sf_seek (input.get (), offset, SEEK_SET) != offset) {
        std::cerr << "Unexpected format, length or seek failure\n";
        return 1;
    }
    std::vector<float> source (2 * frames), preview (2 * frames);
    if (sf_readf_float (input.get (), source.data (), frames) != frames ||
        sf_readf_float (output.get (), preview.data (), frames) != frames) {
        std::cerr << "Short read\n";
        return 1;
    }
    const double gain = std::pow (10., -18. / 20.);
    double worst = 0;
    for (size_t i = 0; i < preview.size (); ++i) {
        if (!std::isfinite (preview[i]) || std::abs (preview[i]) > gain + 1e-7) {
            std::cerr << "Invalid sample at " << i << '\n';
            return 1;
        }
        worst = std::max (worst, std::abs (preview[i] - source[i] * gain));
    }
    std::cout << preview.size () << " samples, max error " << worst << '\n';
    return worst > 1e-7 ? 1 : 0;
}
