FROM node:22-bookworm AS ui
WORKDIR /ui
COPY cat-ui/package.json cat-ui/package-lock.json* ./
RUN npm install
COPY cat-ui ./
RUN npm run build

FROM maven:3.9.9-eclipse-temurin-21 AS build
WORKDIR /app
COPY pom.xml pom.xml
COPY cat-server cat-server
COPY --from=ui /cat-server/src/main/resources/static cat-server/src/main/resources/static
RUN mvn -pl cat-server -am package -DskipTests

FROM eclipse-temurin:21-jre
WORKDIR /app
ENV TZ=Asia/Shanghai
COPY --from=build /app/cat-server/target/cat-server-5.0.0-SNAPSHOT.jar /app/cat-server.jar
EXPOSE 8080 2280
ENTRYPOINT ["java","-jar","/app/cat-server.jar"]
