# Apache MINA SSHD, the Java server inside many integration products and appliances.
FROM maven:3-eclipse-temurin-21 AS libs
RUN for a in sshd-core sshd-sftp sshd-common; do \
    mvn -q dependency:copy -Dartifact=org.apache.sshd:$a:2.15.0 -DoutputDirectory=/libs; done \
  && mvn -q dependency:copy -Dartifact=org.slf4j:slf4j-api:1.7.36 -DoutputDirectory=/libs \
  && mvn -q dependency:copy -Dartifact=org.slf4j:jcl-over-slf4j:1.7.36 -DoutputDirectory=/libs
FROM eclipse-temurin:21-jdk
COPY --from=libs /libs /libs
COPY Server.java /Server.java
CMD ["java", "-cp", "/libs/*", "/Server.java"]
