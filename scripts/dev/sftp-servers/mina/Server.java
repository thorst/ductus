import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import org.apache.sshd.common.file.virtualfs.VirtualFileSystemFactory;
import org.apache.sshd.server.SshServer;
import org.apache.sshd.server.config.keys.AuthorizedKeysAuthenticator;
import org.apache.sshd.server.keyprovider.SimpleGeneratorHostKeyProvider;
import org.apache.sshd.sftp.server.SftpSubsystemFactory;

/** An SFTP server as an embedding product sets MINA up: one account, a virtual root. */
public class Server {
    public static void main(String[] args) throws Exception {
        String password = System.getenv("PASSWORD");
        SshServer server = SshServer.setUpDefaultServer();
        server.setPort(22);
        server.setKeyPairProvider(new SimpleGeneratorHostKeyProvider(Path.of("/host.ser")));
        server.setPasswordAuthenticator((user, given, session) -> user.equals("lab") && given.equals(password));
        server.setPublickeyAuthenticator(new AuthorizedKeysAuthenticator(Path.of("/lab.pub")));
        server.setFileSystemFactory(new VirtualFileSystemFactory(Files.createDirectories(Path.of("/data"))));
        server.setSubsystemFactories(List.of(new SftpSubsystemFactory()));
        server.start();
        System.out.println("listening");
        Thread.currentThread().join();
    }
}
