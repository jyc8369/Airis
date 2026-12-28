import SwiftUI

/// A drawing of a lock screen inside the app. Not a real Live Activity or notification.
struct AirisMockLockScreenView: View {
    var body: some View {
        VStack(spacing: 0) {
            Image(systemName: "lock.fill").font(.system(size: 18))
            Text("12월 27일 일요일")
                .font(.system(size: 20, weight: .medium))
                .padding(.top, 14)
            Text("9:41")
                .font(.system(size: 96, weight: .semibold, design: .rounded))
                .monospacedDigit()
            banner.padding(.top, 20)
            Spacer(minLength: 16)
            activity
            HStack {
                circle("flashlight.off.fill")
                Spacer()
                circle("camera.fill")
            }
            .padding(.horizontal, 30)
            .padding(.top, 22)
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 14)
        .padding(.top, 8)
        .padding(.bottom, 6)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(
            LinearGradient(colors: [Color(red: 0.13, green: 0.16, blue: 0.24), .black], startPoint: .top, endPoint: .bottom)
                .ignoresSafeArea()
        )
    }

    private var banner: some View {
        HStack(alignment: .top, spacing: 12) {
            appIcon
            VStack(alignment: .leading, spacing: 3) {
                HStack {
                    Text("Airis").font(.subheadline.weight(.semibold))
                    Spacer()
                    Text("지금").font(.caption).foregroundStyle(AirisStyle.secondary)
                }
                Text("디스크 정리 완료").font(.subheadline.weight(.semibold))
                Text("18GB를 확보했습니다. 남은 공간은 42%입니다.")
                    .font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(14)
        .background(Color.white.opacity(0.14), in: RoundedRectangle(cornerRadius: 24, style: .continuous))
    }

    private var appIcon: some View {
        Text("A")
            .font(.system(size: 20, weight: .bold, design: .monospaced))
            .frame(width: 38, height: 38)
            .background(.black, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
    }

    private var activity: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                AirisMockDot(engine: .codex)
                Text("Airis · Codex").font(.system(.caption, design: .monospaced))
                    .foregroundStyle(AirisStyle.secondary)
                Spacer()
                Text("01:12").font(.system(.title3, design: .monospaced)).monospacedDigit()
            }
            Text("의존성 업데이트").font(.headline)
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("패키지를 받는 중")
                    .font(.subheadline)
                    .foregroundStyle(AirisStyle.secondary)
            }
            Label("중단", systemImage: "stop.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.red)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 10)
                .background(Color.red.opacity(0.18), in: Capsule())
        }
        .padding(18)
        .background(.black.opacity(0.85), in: RoundedRectangle(cornerRadius: 24, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 24, style: .continuous).stroke(Color.white.opacity(0.14), lineWidth: 0.5))
    }

    private func circle(_ symbol: String) -> some View {
        Image(systemName: symbol)
            .font(.system(size: 20))
            .frame(width: 50, height: 50)
            .background(Color.white.opacity(0.14), in: Circle())
    }
}

#Preview {
    AirisMockLockScreenView().preferredColorScheme(.dark)
}
